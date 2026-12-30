use super::*;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

// A .hor suffix would make the project scanner compile these records as scripts.
const TEXT: &str = ".plants";
const PAINT: &str = ".paint";
const TILE: &str = ".tile";
const HEADER: &[u8] = b"HPNT\x01";
const TILE_HEADER: &[u8; 5] = b"HLND\x01";
const PAINT_LIMIT: usize = 64 << 10;
const PLANT_LIMIT: usize = 16 << 20;

fn name([x, z]: CellKey, suffix: &str) -> String {
    format!("{x}_{z}{suffix}")
}

fn keys(source: &dyn ContentSource, directory: &str) -> BTreeSet<CellKey> {
    let mut keys = BTreeSet::new();
    for path in source.enumerate_files(directory, "*", false) {
        let file = path.rsplit(['/', '\\']).next().unwrap();
        for suffix in [TILE, TEXT, PAINT] {
            let Some((x, z)) = file.strip_suffix(suffix).and_then(|v| v.split_once('_')) else { continue };
            if let (Ok(x), Ok(z)) = (x.parse(), z.parse()) {
                let key = [x, z];
                if name(key, suffix) == file {
                    keys.insert(key);
                }
            }
        }
    }
    keys
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Contents(u8);

impl Contents {
    const HEIGHT: u8 = 1;
    const PLANTS: u8 = 2;
    const TREES: u8 = 4;

    pub(super) fn of(cell: &Delta) -> Self {
        let mut flags = 0;
        if cell.paint.values().any(|paint| paint.height != 0.0) {
            flags |= Self::HEIGHT;
        }
        if !cell.removed.is_empty() || !cell.added.is_empty() {
            flags |= Self::PLANTS;
        }
        if cell.removed.keys().any(|(_, id)| id.layer == Layer::Tree) || cell.added.keys().any(|id| id.layer == Layer::Tree) {
            flags |= Self::TREES;
        }
        Self(flags)
    }

    pub(super) fn height(self) -> bool {
        self.0 & Self::HEIGHT != 0
    }

    pub(super) fn plants(self) -> bool {
        self.0 & Self::PLANTS != 0
    }

    pub(super) fn trees(self) -> bool {
        self.0 & Self::TREES != 0
    }
}

fn tile_header(bytes: &[u8; 10]) -> io::Result<(Contents, usize)> {
    let rest = bytes.strip_prefix(TILE_HEADER).ok_or_else(invalid)?;
    let flags = Contents(rest[0]);
    let length = u32::from_le_bytes(rest[1..].try_into().unwrap()) as usize;
    if flags.0 > 7 || flags.trees() && !flags.plants() || !(HEADER.len()..=PAINT_LIMIT).contains(&length) {
        return Err(invalid());
    }
    Ok((flags, length))
}

pub(super) fn index(source: &dyn ContentSource, directory: &str) -> io::Result<BTreeMap<CellKey, Contents>> {
    let mut index = BTreeMap::new();
    for key in keys(source, directory) {
        if key.iter().any(|v| v.unsigned_abs() > 1_000_000) {
            return Err(invalid());
        }
        let path = format!("{directory}/{}", name(key, TILE));
        let flags = if source.exists(&path) {
            let mut header = [0; 10];
            source.open_read(&path)?.read_exact(&mut header)?;
            tile_header(&header)?.0
        } else {
            // Old projects did not store a header summary. Inspect only those cells that still use the old format.
            Contents::of(&load(source, directory, key)?)
        };
        index.insert(key, flags);
    }
    Ok(index)
}

const LAYERS: [Layer; 15] = {
    use Layer::*;
    [Tree, Bush, Floor, Rock, Flower, Fern, Grass, Scrub, Sapling, Litter, Gravel, Reed, Cattail, Sedge, Deadwood]
};

fn plants(cell: &Delta) -> Vec<u8> {
    let mut text = String::new();
    for (&(seed, id), &[x, y, z]) in &cell.removed {
        writeln!(
            text,
            "remove {:?} {{ cell: ({}, {}), number: {}, member: {}, seed: {seed}, at: ({x}, {y}, {z}) }}",
            id.layer, id.x, id.z, id.number, id.member
        )
        .unwrap();
    }
    for (id, plant) in &cell.added {
        let [x, y, z] = plant.position;
        let model = serde_json::to_string(&plant.model).unwrap();
        writeln!(
            text,
            "add {:?} {{ cell: ({}, {}), number: {}, at: ({x}, {y}, {z}), yaw: {}, scale: {}, model: {model} }}",
            id.layer, id.x, id.z, id.number, plant.yaw, plant.scale
        )
        .unwrap();
    }
    text.into_bytes()
}

fn parse(line: &str) -> Option<Record> {
    let (header, fields) = line.trim().strip_suffix('}')?.split_once('{')?;
    let (op, kind) = header.trim().split_once(' ')?;
    let layer = LAYERS.into_iter().find(|l| format!("{l:?}") == kind.trim())?;
    let (fields, model) = fields.split_once("model:").map_or((fields, None), |(a, b)| (a, Some(b)));
    let mut parts = fields.split([',', '(', ')', ':']).map(str::trim).filter(|v| !v.is_empty());
    macro_rules! field {
        ($name:literal) => {{
            if parts.next()? != $name {
                return None;
            }
            parts.next()?.parse().ok()?
        }};
    }
    let x = field!("cell");
    let z = parts.next()?.parse().ok()?;
    let number = field!("number");
    let mut id = PlantId { x, z, number, layer, member: 0, added: op == "add" };
    let record = match op {
        "remove" if model.is_none() => {
            id.member = field!("member");
            let seed = field!("seed");
            let original = Some([field!("at"), parts.next()?.parse().ok()?, parts.next()?.parse().ok()?]);
            Record::Remove { id, seed, original }
        }
        "add" => {
            let position = [field!("at"), parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
            let plant =
                Addition { position, yaw: field!("yaw"), scale: field!("scale"), model: serde_json::from_str(model?).ok()? };
            Record::Add { id, plant: Some(plant) }
        }
        _ => return None,
    };
    (parts.next().is_none() && record.valid()).then_some(record)
}

// Authored terrain EXR holds a dense 256 by 256 height map. Here each
// touched vertex needs an index and optional paint channels as well.
fn paint(cell: &Delta) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    for (&i, p) in &cell.paint {
        bytes.extend(i.to_le_bytes());
        bytes.push(u8::from(p.grass.is_some()) | u8::from(p.layers.is_some()) << 1);
        bytes.extend(p.height.to_le_bytes());
        bytes.extend(p.grass);
        if let Some(rgb) = p.layers {
            bytes.extend(rgb);
        }
    }
    bytes
}

fn decode(bytes: &[u8], cell: &mut Delta) -> io::Result<()> {
    let mut rest = bytes.strip_prefix(HEADER).ok_or_else(invalid)?;
    while !rest.is_empty() {
        let (head, tail) = rest.split_first_chunk::<7>().ok_or_else(invalid)?;
        rest = tail;
        let i = u16::from_le_bytes([head[0], head[1]]);
        let flags = head[2];
        let height = f32::from_le_bytes(head[3..].try_into().unwrap());
        let grass = if flags & 1 != 0 { Some(rest.split_off_first().copied().ok_or_else(invalid)?) } else { None };
        let layers = if flags & 2 != 0 {
            let (rgb, tail) = rest.split_first_chunk::<3>().ok_or_else(invalid)?;
            rest = tail;
            Some(*rgb)
        } else {
            None
        };
        let value = Paint { height, grass, layers };
        if i >= (SIDE * SIDE) as u16
            || flags > 3
            || value == Paint::default()
            || !(Record::Paint { vertex: [0, 0], value }).valid()
            || cell.paint.insert(i, value).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn decode_plants(bytes: &[u8], path: &str, key: CellKey, cell: &mut Delta) -> io::Result<()> {
    for (i, line) in std::str::from_utf8(bytes).map_err(|_| invalid())?.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let error = || io::Error::new(io::ErrorKind::InvalidData, format!("{path} line {} has an invalid or duplicate plant", i + 1));
        let record = parse(line).ok_or_else(error)?;
        if record.cell() != key
            || !matches!(cell.replace(record), Record::Remove { original: None, .. } | Record::Add { plant: None, .. })
        {
            return Err(error());
        }
    }
    Ok(())
}

fn read(source: &dyn ContentSource, path: &str, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source.open_read(path)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    Ok(bytes)
}

pub fn load(source: &dyn ContentSource, directory: &str, key: CellKey) -> io::Result<Delta> {
    let mut cell = Delta::default();
    if directory.is_empty() {
        return Ok(cell);
    }
    if key.iter().any(|v| v.unsigned_abs() > 1_000_000) {
        return Err(invalid());
    }
    let path = format!("{directory}/{}", name(key, TILE));
    if source.exists(&path) {
        let bytes = read(source, &path, 10 + PAINT_LIMIT + PLANT_LIMIT)?;
        let (header, body) = bytes.split_first_chunk::<10>().ok_or_else(invalid)?;
        let (flags, length) = tile_header(header)?;
        let (paint, plants) = body.split_at_checked(length).ok_or_else(invalid)?;
        if plants.len() > PLANT_LIMIT {
            return Err(invalid());
        }
        decode(paint, &mut cell)?;
        decode_plants(plants, &path, key, &mut cell)?;
        if Contents::of(&cell) != flags {
            return Err(invalid());
        }
        return Ok(cell);
    }
    let path = format!("{directory}/{}", name(key, PAINT));
    if source.exists(&path) {
        decode(&read(source, &path, PAINT_LIMIT)?, &mut cell)?;
    }
    let path = format!("{directory}/{}", name(key, TEXT));
    if source.exists(&path) {
        decode_plants(&read(source, &path, PLANT_LIMIT)?, &path, key, &mut cell)?;
    }
    Ok(cell)
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    result.and_then(|_| fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(tmp);
    })
}

pub(super) fn save(
    shared: &Shared,
    key: CellKey,
    new: Option<&Delta>,
    paths: &mut Vec<PathBuf>,
) -> io::Result<()> {
    if shared.directory.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "choose a landscape edit folder"));
    }
    let directory = shared
        .source
        .disk_path(&shared.directory)
        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "read-only landscape"))?;
    let path = directory.join(name(key, TILE));
    let legacy = [TEXT, PAINT].map(|suffix| directory.join(name(key, suffix)));
    let empty = Delta::default();
    if new.is_some() || legacy.iter().any(|path| path.exists()) {
        let cell = new.unwrap_or(&empty);
        let (paint, plants) = (paint(cell), plants(cell));
        if paint.len() > PAINT_LIMIT || plants.len() > PLANT_LIMIT {
            return Err(invalid());
        }
        let flags = [Contents::of(cell).0];
        let length = (paint.len() as u32).to_le_bytes();
        write(&path, &[TILE_HEADER.as_slice(), &flags, &length, &paint, &plants].concat())?;
    }
    // The new tile takes precedence as soon as it is written. If a later cleanup is interrupted,
    // even an empty tile stops old data from coming back.
    for old in legacy {
        match fs::remove_file(&old) {
            Ok(()) => paths.push(old),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    if new.is_none()
        && let Err(error) = fs::remove_file(&path)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    paths.push(path);
    Ok(())
}
