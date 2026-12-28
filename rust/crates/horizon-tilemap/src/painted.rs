//! Maps painted in Hex, `cave.tiles.hor`, a file with data as HIDL has it. Everything that shows a map of Tiled shows
//! them as well, since they become the same [`TileMap`].
//!
//! In the file y goes up and cell (0, 0) has its lower left corner at the place of the entity. The rows of a
//! [`TileMap`] go down, so cell `y` is its row `-1 - y`.

use std::collections::{BTreeMap, HashMap};

use glam::{Vec2, Vec3};
use hidl_syntax::{
    Span,
    data::{self, Entry, Item, Value},
};

use crate::map::{
    ObjectAlignment, TileDef, TileFlip, TileMap, TileMapError, TileMapLayer, TileMapLayerKind, TileSetInfo,
};
use crate::properties::{PropertyValue, TileMapProperties};

/// The letter for a cell with nothing in it.
const EMPTY: char = '.';
/// No map goes further than this from the place of its entity, in cells.
const FAR: f64 = 1e6;
/// The most cells from corner to corner. All layers have as many, so that a single tile far away would cost memory for
/// everything between.
const MOST: i64 = 1 << 24;
/// So many cells more than needed are made ready when a script puts a tile outside, so that a row of them doesn't move
/// the map each time.
const ROOM: i32 = 16;

/// What a map that was painted has beside one of Tiled.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Painted {
    /// The sign and the way of each kind. The one of tile `gid` stands at `gid - 1`.
    kinds: Vec<(char, TileFlip)>,
    /// The cells that a script changed, by layer, column and row, with the sign of the file and the one since then.
    put: BTreeMap<(String, i32, i32), (char, char)>,
}

type Wrong = (Span, String);
type Read<T> = Result<T, Wrong>;

fn whole(item: &Item<'_>) -> Option<i32> {
    let Value::Number(number) = item.value else { return None };
    let value = number.value();
    (number.unit.is_empty() && value.fract() == 0.0 && value.abs() <= FAR).then_some(value as i32)
}

fn pair(item: &Item<'_>, what: &str) -> Read<(i32, i32)> {
    let both = match &item.value {
        Value::Vector(items) if items.len() == 2 => whole(&items[0]).zip(whole(&items[1])),
        _ => None,
    };
    both.ok_or_else(|| (item.span, format!("{what} must be 2 integers, such as (16, 16)")))
}

fn size(item: &Item<'_>) -> Read<Vec2> {
    match pair(item, "A size")? {
        (width @ 1..=4096, height @ 1..=4096) => Ok(Vec2::new(width as f32, height as f32)),
        _ => Err((item.span, "A size must be from 1 to 4096 pixels".into())),
    }
}

/// The entries of a block. What else stands in one is for whoever knows it.
struct Fields<'e, 'a>(&'e [Entry<'a>]);

impl<'e, 'a> Fields<'e, 'a> {
    fn of(item: &'e Item<'a>, what: &str) -> Read<Self> {
        match &item.value {
            Value::Block(entries) => Ok(Self(entries)),
            _ => Err((item.span, format!("{what} must be a block: `{{ … }}`"))),
        }
    }

    fn get(&self, key: &str) -> Option<&'e Item<'a>> {
        self.0.iter().find(|entry| entry.key == key).map(|entry| &entry.item)
    }

    /// The entries of the block at `key`, none if there is no such block.
    fn block(&self, key: &str) -> Read<&'e [Entry<'a>]> {
        self.get(key).map_or(Ok(&[]), |item| Self::of(item, &format!("`{key}`")).map(|fields| fields.0))
    }

    fn flag(&self, key: &str, otherwise: bool) -> Read<bool> {
        self.get(key).map_or(Ok(otherwise), |item| match item.value {
            Value::Bool(value) => Ok(value),
            _ => Err((item.span, format!("`{key}` must be true or false"))),
        })
    }

    fn pixels(&self, key: &str) -> Read<f32> {
        self.get(key).map_or(Ok(0.0), |item| match whole(item) {
            Some(pixels @ 0..=4096) => Ok(pixels as f32),
            _ => Err((item.span, format!("`{key}` must be a number of pixels"))),
        })
    }
}

/// Flipped to the side, flipped upside down, and then turned to the left by quarters, as Tiled says it.
fn way(flip_x: bool, flip_y: bool, quarters: u8) -> TileFlip {
    // Where a tile puts this point tells the eight ways apart.
    let mut to = Vec2::new(1.0, 2.0);
    if flip_x {
        to.x = -to.x;
    }
    if flip_y {
        to.y = -to.y;
    }
    for _ in 0..quarters {
        to = to.perp();
    }
    let is_across = to.x.abs() > to.y.abs();
    let (mut flip, from) = match is_across {
        true => (TileFlip::DIAGONAL, Vec2::new(-2.0, -1.0)),
        false => (TileFlip::NONE, Vec2::new(1.0, 2.0)),
    };
    if to.x != from.x {
        flip |= TileFlip::HORIZONTAL;
    }
    if to.y != from.y {
        flip |= TileFlip::VERTICAL;
    }
    flip
}

fn sign(entry: &Entry<'_>) -> Read<char> {
    let mut letters = entry.key.chars();
    let letter = letters.next().filter(|letter| letters.next().is_none() && !letter.is_whitespace() && *letter != EMPTY);
    letter.ok_or_else(|| (entry.key_span, format!("The symbol of a tile type must be a single character, not \"{}\"", entry.key)))
}

/// A kind of tile, with its way.
fn kind(fields: &Fields<'_, '_>, span: Span, set: &TileSetInfo, directory: &str) -> Read<(TileDef, TileFlip)> {
    let at = fields.get("tile").ok_or_else(|| (span, "A tile type requires its position in the image: `tile: (0, 0)`".to_owned()))?;
    let (column @ 0.., row @ 0..) = pair(at, "A tile")? else {
        return Err((at.span, "Tile positions start at (0, 0): column, row".into()));
    };
    let quarters = match fields.get("turn").map(|item| (&item.value, item.span)) {
        None => 0,
        Some((Value::Number(turn), _)) if turn.unit == "deg" && [0.0, 90.0, 180.0, 270.0].contains(&turn.value()) => {
            (turn.value() / 90.0) as u8
        }
        Some((_, span)) => return Err((span, "A tile can only be rotated by 90deg, 180deg or 270deg".into())),
    };
    let mut properties = HashMap::new();
    if fields.flag("solid", false)? {
        properties.insert("collidable".to_owned(), PropertyValue::Bool(true));
    }
    let along = |count: i32, side: f32| set.margin + count as f32 * (side + set.spacing);
    let tile = TileDef {
        class: String::new(),
        properties: TileMapProperties::new(properties, directory.to_owned()),
        image_path: set.image_path.clone(),
        image_width: 0,
        image_height: 0,
        x: along(column, set.tile_width),
        y: along(row, set.tile_height),
        width: set.tile_width,
        height: set.tile_height,
        animation: Vec::new(),
        collision: Vec::new(),
        collision_shapes: Vec::new(),
    };
    Ok((tile, way(fields.flag("flip_x", false)?, fields.flag("flip_y", false)?, quarters)))
}

/// The rows of a layer from the row `top` of the map on.
struct Rows<'e> {
    top: i32,
    texts: Vec<Row<'e>>,
}

/// What lies in a row, from its first tile to its last.
struct Row<'e> {
    left: i32,
    text: &'e str,
    span: Span,
}

fn rows<'e>(fields: &Fields<'e, '_>) -> Read<Rows<'e>> {
    let (left, y) = fields.get("at").map_or(Ok((0, 0)), |item| pair(item, "`at`"))?;
    let texts = match fields.get("rows") {
        None => Vec::new(),
        Some(Item { value: Value::List(rows), .. }) => {
            let text = |row: &'e Item<'_>| {
                let Value::Text(whole) = &row.value else { return Err((row.span, "A row must be text".to_owned())) };
                let text = whole.trim_start_matches(EMPTY);
                // An editor may keep `at` when somebody rubs out what lies on the left. A row that is too long for this
                // ends too far away as well.
                let left = left.saturating_add(i32::try_from(whole.len() - text.len()).unwrap_or(i32::MAX));
                let text = text.trim_end_matches(|sign: char| sign == EMPTY || sign.is_whitespace());
                Ok(Row { left, text, span: row.span })
            };
            rows.iter().map(text).collect::<Read<_>>()?
        }
        Some(item) => return Err((item.span, "`rows` must be a list of texts".into())),
    };
    Ok(Rows { top: -1 - y, texts })
}

impl TileMap {
    /// Reads a map that was painted, from the text of its `.tiles.hor`. What is wrong with it is said with its line.
    pub fn read_painted(text: &str, path: &str) -> Result<Self, TileMapError> {
        let wrong = |(span, message): Wrong| {
            let before = text.get(..span.start).unwrap_or(text);
            let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
            TileMapError::Parse(format!("{path}, line {line}: {message}"))
        };
        let data = data::read(text).map_err(|found| {
            let first = found.into_iter().next();
            wrong(first.map_or_else(|| (Span::default(), "Not a tilemap".to_owned()), |first| (first.span, first.message)))
        })?;
        Self::from_data(&data, path).map_err(wrong)
    }

    fn from_data(data: &data::Data<'_>, path: &str) -> Read<Self> {
        if data.kind != "tiles" {
            return Err((data.kind_span, "A tilemap must start with `tiles {`".into()));
        }
        let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let fields = Fields(&data.entries);
        let cell = fields.get("size").ok_or_else(|| (data.kind_span, "The tilemap has no `size` for its cells".to_owned()))?;
        let cell = size(cell)?;

        let mut signs = HashMap::new();
        let mut painted = Painted::default();
        let mut tilesets = Vec::new();
        for entry in fields.block("sets")? {
            let fields = Fields::of(&entry.item, "A set")?;
            let image = match fields.get("image").map(|item| &item.value) {
                Some(Value::Text(image)) => image.clone(),
                _ => return Err((entry.key_span, format!("Tile set '{}' has no `image`", entry.key))),
            };
            let tile = fields.get("size").map_or(Ok(cell), size)?;
            let mut set = TileSetInfo {
                first_gid: painted.kinds.len() as u32 + 1,
                source_path: None,
                name: entry.key.clone().into_owned(),
                tile_width: tile.x,
                tile_height: tile.y,
                tile_count: 0,
                columns: 0,
                spacing: fields.pixels("spacing")?,
                margin: fields.pixels("margin")?,
                image_path: Some(image),
                image_width: 0,
                tile_offset: Vec2::ZERO,
                object_alignment: ObjectAlignment::Unspecified,
                tiles: HashMap::new(),
            };
            for entry in fields.block("kinds")? {
                let sign = sign(entry)?;
                let fields = Fields::of(&entry.item, "A tile type")?;
                let (tile, way) = kind(&fields, entry.item.span, &set, directory)?;
                set.tiles.insert(painted.kinds.len() as u32 + 1 - set.first_gid, tile);
                painted.kinds.push((sign, way));
                if signs.insert(sign, painted.kinds.len() as u32).is_some() {
                    return Err((entry.key_span, format!("Symbol '{sign}' is already used in another tile set")));
                }
            }
            // Each kind says itself where it is in the picture.
            set.image_path = None;
            tilesets.push(set);
        }

        let mut layers = Vec::new();
        for entry in fields.block("layers")? {
            let fields = Fields::of(&entry.item, "A layer")?;
            layers.push((entry, rows(&fields)?, fields));
        }
        let (left, top, width, height) = Self::reach_of(layers.iter().map(|(_, rows, _)| rows)).ok_or_else(|| {
            (data.kind_span, format!("The tilemap exceeds the limit of {MOST} cells"))
        })?;
        let mut map = Self {
            path: path.to_owned(),
            origin: Vec2::ZERO,
            parallax_origin: Vec2::ZERO,
            opacity: 1.0,
            time: 0.0,
            snap_parallax: false,
            width,
            height,
            left,
            top,
            tile_size: cell,
            background_color: None,
            properties: TileMapProperties::empty(),
            layers: Vec::with_capacity(layers.len()),
            objects: Default::default(),
            tilesets: tilesets.into(),
            dependencies: Vec::new(),
            directory: directory.to_owned(),
            painted: None,
            reach: Default::default(),
        };
        let ways: Vec<TileFlip> = painted.kinds.iter().map(|(_, way)| *way).collect();
        // A large map has a million signs, and nearly all of them are plain ones.
        let mut plain = [0; 128];
        for (sign, gid) in signs.iter().filter(|(sign, _)| sign.is_ascii()) {
            plain[*sign as usize] = *gid;
        }
        for (entry, rows, fields) in layers {
            let mut layer = map.new_layer(&entry.key);
            layer.is_foreground = fields.flag("front", false)?;
            layer.visible = fields.flag("visible", true)?;
            let (gids, flips) = (&mut *layer.gids, &mut *layer.flips);
            for (row, Row { left: first, text, span }) in rows.texts.iter().enumerate().filter(|(_, row)| !row.text.is_empty()) {
                let start = (rows.top + row as i32 - top) as usize * width as usize + (first - left) as usize;
                for (at, sign) in (start..).zip(text.chars()).filter(|(_, sign)| *sign != EMPTY) {
                    let known = plain.get(sign as usize).copied().or_else(|| signs.get(&sign).copied());
                    let gid = known.filter(|gid| *gid != 0);
                    let gid = gid.ok_or_else(|| (*span, format!("Tile type '{sign}' not found in `sets`")))?;
                    gids[at] = gid;
                    flips[at] = ways[gid as usize - 1];
                }
            }
            map.layers.push(layer);
        }
        map.painted = Some(painted.into());
        Ok(map)
    }

    /// Left, top, width and height of all that lies in these layers. `None` if that is too much.
    fn reach_of<'e>(layers: impl Iterator<Item = &'e Rows<'e>>) -> Option<(i32, i32, i32, i32)> {
        let mut reach: Option<(i32, i32, i32, i32)> = None;
        for rows in layers {
            for (y, row) in (rows.top..).zip(&rows.texts).filter(|(_, row)| !row.text.is_empty()) {
                let right = row.left.checked_add(i32::try_from(row.text.chars().count()).ok()?)?;
                let (left, top, far, bottom) = reach.unwrap_or((row.left, y, right, y + 1));
                reach = Some((left.min(row.left), top.min(y), far.max(right), bottom.max(y + 1)));
            }
        }
        let (left, top, right, bottom) = reach.unwrap_or_default();
        let (width, height) = (right - left, bottom - top);
        (i64::from(width) * i64::from(height) <= MOST).then_some((left, top, width, height))
    }

    fn new_layer(&self, name: &str) -> TileMapLayer {
        let cells = self.width as usize * self.height as usize;
        TileMapLayer {
            name: name.to_owned(),
            class: String::new(),
            kind: TileMapLayerKind::Tiles,
            group: String::new(),
            properties: TileMapProperties::empty(),
            visible: true,
            opacity: 1.0,
            tint: Vec3::ONE,
            parallax: Vec2::ONE,
            world_offset: Vec2::ZERO,
            scroll: Vec2::ZERO,
            drift: Vec2::ZERO,
            emissive: 0.0,
            is_foreground: false,
            is_collidable: false,
            is_one_way: false,
            casts_shadows: false,
            blocks_light: false,
            image_path: None,
            repeat_x: false,
            repeat_y: false,
            image_x: 0.0,
            image_y: 0.0,
            gids: vec![0; cells].into(),
            flips: vec![TileFlip::NONE; cells].into(),
            width: self.width,
            height: self.height,
            left: self.left,
            top: self.top,
        }
    }

    /// Whether it is from a `.tiles.hor` and not from Tiled.
    pub fn is_painted(&self) -> bool {
        self.painted.is_some()
    }

    /// Where its lower left corner lies from the place of its entity. A map of Tiled has it there.
    pub fn corner(&self) -> Vec2 {
        match &self.painted {
            Some(_) => Vec2::new(self.left as f32, -(self.top + self.height) as f32) * self.tile_size,
            None => Vec2::ZERO,
        }
    }

    /// The sign of what lies in a cell of a painted map, counted as in its file. `None` for nothing.
    pub fn painted_at(&self, layer: usize, x: i32, y: i32) -> Option<char> {
        let (gid, _) = self.layers.get(layer)?.get_tile_gid(x, -1 - y)?;
        self.sign_of(gid)
    }

    fn sign_of(&self, gid: u32) -> Option<char> {
        let kinds = &self.painted.as_ref()?.kinds;
        kinds.get((gid as usize).checked_sub(1)?).map(|(sign, _)| *sign)
    }

    /// Puts a kind of tile into a cell of a painted map, or nothing. The map grows if the cell is outside. `false` if
    /// there is no such layer or kind, or if the cell is too far away.
    pub fn put(&mut self, layer: usize, x: i32, y: i32, sign: Option<char>) -> bool {
        let row = -1 - y;
        let Some(painted) = &self.painted else { return false };
        if layer >= self.layers.len() {
            return false;
        }
        let (gid, flip) = match sign {
            None => (0, TileFlip::NONE),
            Some(sign) => match painted.kinds.iter().position(|(kind, _)| *kind == sign) {
                Some(at) => (at as u32 + 1, painted.kinds[at].1),
                None => return false,
            },
        };
        if !self.contains(x, row) && (gid == 0 || !self.make_room(x, row)) {
            // Outside there is nothing already.
            return gid == 0;
        }
        let was = self.painted_at(layer, x, y).unwrap_or(EMPTY);
        let now = sign.unwrap_or(EMPTY);
        self.layers[layer].set_tile(x, row, gid, flip);
        let key = (self.layers[layer].name.clone(), x, row);
        if let Some(painted) = &mut self.painted
            && was != now
        {
            let cell = painted.put.entry(key.clone()).or_insert((was, now));
            cell.1 = now;
            if cell.0 == now {
                painted.put.remove(&key);
            }
        }
        true
    }

    /// Makes the map large enough for a cell. Whether it is.
    fn make_room(&mut self, x: i32, row: i32) -> bool {
        if f64::from(x).abs() > FAR || f64::from(row).abs() > FAR {
            return false;
        }
        let is_empty = self.width == 0 || self.height == 0;
        // The side that is long enough stays as it is.
        let stretch = |start: i32, count: i32, to: i32| match to {
            _ if is_empty => (to, to + 1),
            to if to < start => (to - ROOM, start + count),
            to if to >= start + count => (start, to + 1 + ROOM),
            _ => (start, start + count),
        };
        let ((left, right), (top, bottom)) = (stretch(self.left, self.width, x), stretch(self.top, self.height, row));
        let (width, height) = (right - left, bottom - top);
        if i64::from(width) * i64::from(height) > MOST {
            return false;
        }
        let corner = self.corner();
        let old = (self.left, self.top, self.width as usize);
        (self.left, self.top, self.width, self.height) = (left, top, width, height);
        self.origin += self.corner() - corner;
        let cells = width as usize * height as usize;
        let start = (old.1 - top).max(0) as usize * width as usize + (old.0 - left).max(0) as usize;
        for layer in &mut self.layers {
            let (gids, flips) = (std::mem::take(&mut layer.gids), std::mem::take(&mut layer.flips));
            layer.gids = vec![0; cells].into();
            layer.flips = vec![TileFlip::NONE; cells].into();
            if old.2 > 0 {
                let rows = gids.chunks_exact(old.2).zip(flips.chunks_exact(old.2));
                for (at, (gids, flips)) in (start..).step_by(width as usize).zip(rows) {
                    layer.gids[at..at + old.2].copy_from_slice(gids);
                    layer.flips[at..at + old.2].copy_from_slice(flips);
                }
            }
            (layer.left, layer.top, layer.width, layer.height) = (left, top, width, height);
        }
        true
    }

    /// Takes over what scripts have put into `before`, an earlier state of the same file. A cell that somebody has
    /// painted since then is as in the file.
    pub fn keep_changes_of(&mut self, before: &Self) {
        let Some(changes) = before.painted.as_ref().filter(|_| self.is_painted()) else { return };
        for ((name, x, row), (was, now)) in &changes.put {
            let Some(layer) = self.layers.iter().position(|layer| layer.name == *name) else { continue };
            let y = -1 - row;
            if self.painted_at(layer, *x, y).unwrap_or(EMPTY) == *was {
                self.put(layer, *x, y, (*now != EMPTY).then_some(*now));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAVE: &str = r##"// The first cave.
tiles {
    size: (16, 16),
    sets: {
        "höhle": {
            image: "tiles/cave.png",
            margin: 1,
            spacing: 2,
            kinds: {
                "#": { tile: (0, 0), solid: true },
                "~": { tile: (5, 1), flip_x: true, wet: true },
                "+": { tile: (0, 3), solid: true },
            },
        },
        trees: { image: "tiles/trees.png", size: (32, 48), kinds: { T: { tile: (1, 0), turn: 90deg } } },
    },
    layers: {
        ground: {
            at: (-2, 1),
            rows: [
                "",
                ".##...~~..",
                // The floor.
                "+#######",
            ],
        },
        walls: { visible: false, rows: ["#"] },
        "in front": { front: true, at: (1, 2), rows: ["T"] },
    },
}
"##;

    fn cave() -> TileMap {
        TileMap::read_painted(CAVE, "maps/cave.tiles.hor").unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn cells_lie_where_the_file_says() {
        let map = cave();
        assert_eq!(map.image_paths().collect::<std::collections::BTreeSet<_>>(), ["tiles/cave.png", "tiles/trees.png"].into());
        // From (-2, -1) to (5, 2).
        assert_eq!((map.width, map.height, map.corner()), (8, 4, Vec2::new(-32.0, -16.0)));
        let ground = [(-1, 0), (4, 0), (-2, 0), (-2, -1), (5, -1), (-2, 1), (6, 0), (0, 2)].map(|(x, y)| map.painted_at(0, x, y));
        assert_eq!(ground, [Some('#'), Some('~'), None, Some('+'), Some('#'), None, None, None]);
        assert_eq!((map.painted_at(1, 0, 0), map.painted_at(2, 1, 2)), (Some('#'), Some('T')));
        let shown: Vec<_> = map.layers.iter().map(|layer| (layer.visible, layer.is_foreground)).collect();
        assert_eq!(shown, [(true, false), (false, false), (true, true)]);
        // The middle of cell (0, 0) is half a tile up and right from the entity.
        let mut map = map;
        map.relocate(Vec2::new(100.0, 200.0) + map.corner());
        assert_eq!(map.tile_to_world(0, -1), Vec2::new(108.0, 208.0));
        assert_eq!(map.world_to_tile(Vec2::new(99.0, 217.0)), (-1, -2));
    }

    #[test]
    fn what_is_empty_beside_the_tiles_costs_nothing() {
        let map = |at: &str, row: &str| {
            let sets = "sets: { a: { image: \"a.png\", kinds: { \"#\": { tile: (0, 0) } } } }";
            let text = format!("tiles {{ size: (8, 8), {sets}, layers: {{ a: {{ at: {at}, rows: [\"{row}\"] }} }} }}");
            TileMap::read_painted(&text, "a").unwrap()
        };
        let far = map("(-900000, 0)", &format!("{}#", ".".repeat(900_000)));
        assert_eq!((far.width, far.height, far.painted_at(0, 0, 0)), (1, 1, Some('#')));
        let some = map("(-5, 3)", "..#.#...");
        assert_eq!((some.width, some.height, some.corner()), (3, 1, Vec2::new(-24.0, 24.0)));
        assert_eq!([-4, -3, -2, -1].map(|x| some.painted_at(0, x, 3)), [None, Some('#'), None, Some('#')]);
        let none = map("(-900000, 0)", &".".repeat(900_000));
        assert_eq!((none.width, none.height), (0, 0));
    }

    #[test]
    fn a_kind_is_a_piece_of_its_picture() {
        let map = cave();
        let (gid, flip) = map.layers[0].get_tile_gid(4, -1).unwrap();
        let tile = map.tile_ref(gid).unwrap();
        assert_eq!((tile.image_path, flip), ("tiles/cave.png", TileFlip::HORIZONTAL));
        // One pixel around all, two between them.
        assert_eq!(tile.source.to_array(), [91.0, 19.0, 107.0, 35.0]);
        let (gid, _) = map.layers[2].get_tile_gid(1, -3).unwrap();
        let tree = map.tile_ref(gid).unwrap();
        assert_eq!((tree.source.to_array(), tree.size), ([32.0, 0.0, 64.0, 48.0], Vec2::new(32.0, 48.0)));
    }

    /// Against the order that is written down in the renderer, diagonal, then to the side, then upside down.
    #[test]
    fn a_tile_is_flipped_and_then_turned_to_the_left() {
        for (flip_x, flip_y, quarters) in (0..16u8).map(|n| (n & 1 != 0, n & 2 != 0, n >> 2)) {
            let from = Vec2::new(3.0, 5.0);
            let mut wanted = Vec2::new(if flip_x { -from.x } else { from.x }, if flip_y { -from.y } else { from.y });
            (0..quarters).for_each(|_| wanted = Vec2::new(-wanted.y, wanted.x));
            let flip = way(flip_x, flip_y, quarters);
            let mut to = if flip.contains(TileFlip::DIAGONAL) { Vec2::new(-from.y, -from.x) } else { from };
            if flip.contains(TileFlip::HORIZONTAL) {
                to.x = -to.x;
            }
            if flip.contains(TileFlip::VERTICAL) {
                to.y = -to.y;
            }
            assert_eq!(to, wanted, "{flip_x} {flip_y} {quarters}");
        }
    }

    #[test]
    fn solid_tiles_are_walls_in_a_layer_that_is_not_drawn_too() {
        let map = cave();
        let walls = |name: &str| {
            let all = map.build_colliders_detailed(None);
            all.into_iter().filter(|wall| wall.layer_name == name).count()
        };
        assert_eq!((walls("walls"), walls("in front")), (1, 0));
        assert!(walls("ground") > 0);
    }

    #[test]
    fn a_map_grows_where_a_script_puts_a_tile() {
        let mut map = cave();
        map.relocate(Vec2::new(100.0, 200.0) + map.corner());
        let place = map.tile_to_world(3, -2);
        for (x, y) in [(-40, 3), (30, -20), (0, 60)] {
            assert!(map.put(0, x, y, Some('+')));
            assert_eq!(map.painted_at(0, x, y), Some('+'));
            assert_eq!(map.tile_to_world(3, -2), place);
            assert_eq!(map.tile_to_world(x, -1 - y), Vec2::new(108.0, 208.0) + Vec2::new(x as f32, y as f32) * 16.0);
        }
        assert_eq!([(-1, 0), (4, 0), (5, -1), (5, 0)].map(|(x, y)| map.painted_at(0, x, y)), [Some('#'), Some('~'), Some('#'), Some('~')]);
        assert_eq!(map.painted_at(2, 1, 2), Some('T'));
        let before = (map.width, map.height);
        assert!(map.put(0, 5000, 0, None), "there is nothing already");
        assert!(!map.put(0, 900_000, 900_000, Some('#')) && !map.put(0, 0, 0, Some('?')) && !map.put(3, 0, 0, None));
        assert_eq!((map.width, map.height), before);
        // One without any tile yet.
        let mut empty = TileMap::read_painted("tiles { size: (8, 8), sets: { a: { image: \"a.png\", kinds: { x: { tile: (0, 0) } } } }, layers: { a: {} } }", "a").unwrap();
        assert_eq!((empty.width, empty.height), (0, 0));
        assert!(empty.put(0, 3, -4, Some('x')) && empty.painted_at(0, 3, -4) == Some('x'));
        assert_eq!(empty.corner(), Vec2::new(24.0, -32.0));
    }

    #[test]
    fn what_a_script_put_there_outlives_a_stroke_elsewhere() {
        let mut map = cave();
        // A hole, a new wall, a tile that is painted over later, and one that is put back.
        for (x, y, sign) in [(-1, 0, None), (20, 0, Some('+')), (4, 0, Some('+')), (0, 0, None), (0, 0, Some('#'))] {
            assert!(map.put(0, x, y, sign));
        }
        // Another kind in front of the others, and a stroke in the cell with the water.
        let text = CAVE.replace("\"#\": {", "o: { tile: (9, 9) },\n                \"#\": {").replace(".##...~~..", ".##...o~..");
        let mut next = TileMap::read_painted(&text, "maps/cave.tiles.hor").unwrap();
        next.keep_changes_of(&map);
        let cells = [(-1, 0), (20, 0), (4, 0), (0, 0), (5, 0)].map(|(x, y)| next.painted_at(0, x, y));
        assert_eq!(cells, [None, Some('+'), Some('o'), Some('#'), Some('~')]);
        // And the one after that.
        let mut last = cave();
        last.keep_changes_of(&next);
        assert_eq!((last.painted_at(0, -1, 0), last.painted_at(0, 4, 0)), (None, Some('~')));
    }

    #[test]
    fn what_is_wrong_is_said_with_its_line() {
        for (out, put, wanted) in [
            ("tiles {", "tile {", "line 2: A tilemap must start"),
            (".##...~~..", ".x", "line 22: Tile type 'x' not found"),
            ("T: {", "\"#\": {", "line 15: Symbol '#' is already used"),
            ("\"~\": {", "\"~~\": {", "line 11: The symbol of a tile type must be a single character"),
            ("{ tile: (5, 1), flip_x: true, wet: true }", "{ solid: true }", "line 11: A tile type requires its position"),
            ("turn: 90deg", "turn: 45deg", "line 15: A tile can only be rotated"),
            ("at: (-2, 1)", "at: (-2, 1.5)", "line 19: `at` must be 2 integers"),
            ("at: (-2, 1)", "at: (-900000, 900000)", "exceeds the limit"),
            ("visible: false", "visible: 0", "line 27: `visible` must be true or false"),
        ] {
            let text = CAVE.replacen(out, put, 1);
            assert_ne!(text, CAVE, "{out}");
            let said = TileMap::read_painted(&text, "maps/cave.tiles.hor").expect_err(put).to_string();
            assert!(said.starts_with("maps/cave.tiles.hor, ") && said.contains(wanted), "{put}: {said}");
        }
    }
}
