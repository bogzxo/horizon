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
const JOURNAL: &str = ".landscape-saving";
const LOCK: &str = ".landscape.lock";
const JOURNAL_LIMIT: usize = 1 << 20;

pub(super) type Pending = BTreeMap<CellKey, bool>;
pub(super) type Stamp = (Option<std::time::SystemTime>, u64);
pub(super) type Stamps = BTreeMap<CellKey, Stamp>;

#[derive(Default)]
pub(super) struct Committed {
    pub paths: Vec<PathBuf>,
    pub stamps: Vec<(CellKey, Option<Stamp>)>,
}

pub(super) fn stamp(source: &dyn ContentSource, directory: &str, key: CellKey) -> Option<Stamp> {
    let path = source.disk_path(&format!("{directory}/{}", name(key, TILE)))?;
    let metadata = path.metadata().ok()?;
    Some((metadata.modified().ok(), metadata.len()))
}

pub(super) fn stamps(directory: &Path) -> io::Result<Option<Stamps>> {
    if directory.join(JOURNAL).try_exists()? {
        return Ok(None);
    }
    let mut stamps = Stamps::new();
    let files = match fs::read_dir(directory) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Some(stamps)),
        result => result?,
    };
    for entry in files {
        let entry = entry?;
        let Some(key) = entry.file_name().to_str().and_then(|file| key(file, TILE)) else { continue };
        let metadata = match entry.metadata() {
            Err(why) if why.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if metadata.is_file() {
            stamps.insert(key, (metadata.modified().ok(), metadata.len()));
        }
    }
    Ok(Some(stamps))
}

fn name([x, z]: CellKey, suffix: &str) -> String {
    format!("{x}_{z}{suffix}")
}

fn key(file: &str, suffix: &str) -> Option<CellKey> {
    let (x, z) = file.strip_suffix(suffix)?.split_once('_')?;
    let key = [x.parse().ok()?, z.parse().ok()?];
    (name(key, suffix) == file).then_some(key)
}

fn valid_key(key: CellKey) -> bool {
    key.iter().all(|v| v.unsigned_abs() <= 1_000_000)
}

fn previous_name(key: CellKey) -> String {
    format!(".{}-before-save", name(key, TILE))
}

fn visible_name(key: CellKey, pending: &Pending) -> Option<String> {
    match pending.get(&key) {
        Some(true) => Some(previous_name(key)),
        Some(false) => None,
        None => Some(name(key, TILE)),
    }
}

fn parse_journal(bytes: &[u8]) -> io::Result<Pending> {
    let entries: Vec<(CellKey, bool)> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let mut pending = BTreeMap::new();
    for (key, previous) in entries {
        if !valid_key(key) || pending.insert(key, previous).is_some() {
            return Err(invalid());
        }
    }
    Ok(pending)
}

pub(super) fn pending(source: &dyn ContentSource, directory: &str) -> io::Result<Pending> {
    let path = format!("{directory}/{JOURNAL}");
    if directory.is_empty() || !source.exists(&path) {
        return Ok(Pending::new());
    }
    match read(source, &path, JOURNAL_LIMIT) {
        Ok(bytes) => parse_journal(&bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Pending::new()),
        Err(error) => Err(error),
    }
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

pub(super) fn index(source: &dyn ContentSource, directory: &str) -> io::Result<(BTreeMap<CellKey, Contents>, Vec<String>)> {
    let pending = pending(source, directory)?;
    let mut index = BTreeMap::new();
    let mut keys: BTreeSet<_> = pending.keys().copied().collect();
    let mut old = Vec::new();
    for path in source.enumerate_files(directory, "*", false) {
        let file = path.rsplit(['/', '\\']).next().unwrap();
        if let Some(key) = key(file, TILE) {
            if !valid_key(key) {
                return Err(invalid());
            }
            keys.insert(key);
        } else if key(file, TEXT).is_some() || key(file, PAINT).is_some() {
            old.push(file.to_owned());
        }
    }
    for key in keys {
        if let Some(file) = visible_name(key, &pending) {
            let mut header = [0; 10];
            let path = format!("{directory}/{file}");
            let (flags, _) = source.open_read(&path).and_then(|mut file| file.read_exact(&mut header))
                .and_then(|()| tile_header(&header)).map_err(|why| read_failure(&path, why))?;
            index.insert(key, flags);
        }
    }
    old.sort();
    Ok((index, old))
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
        let flags = u8::from(p.grass.is_some()) | u8::from(p.layers.is_some()) << 1
            | u8::from(p.grass_mix != 255) << 2 | u8::from(p.layer_mix != 255) << 3;
        bytes.push(flags);
        bytes.extend(p.height.to_le_bytes());
        bytes.extend(p.grass);
        if let Some(rgb) = p.layers {
            bytes.extend(rgb);
        }
        if flags & 4 != 0 { bytes.push(p.grass_mix); }
        if flags & 8 != 0 { bytes.push(p.layer_mix); }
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
        let grass_mix = if flags & 4 != 0 { *rest.split_off_first().ok_or_else(invalid)? } else { 255 };
        let layer_mix = if flags & 8 != 0 { *rest.split_off_first().ok_or_else(invalid)? } else { 255 };
        let value = Paint { height, grass, layers, grass_mix, layer_mix };
        if i >= (SIDE * SIDE) as u16
            || flags > 15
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

pub(super) fn load(source: &dyn ContentSource, directory: &str, key: CellKey, pending: &Pending) -> io::Result<Delta> {
    if directory.is_empty() {
        return Ok(Delta::default());
    }
    if !valid_key(key) {
        return Err(invalid());
    }
    let Some(file) = visible_name(key, pending) else { return Ok(Delta::default()) };
    let path = format!("{directory}/{file}");
    if pending.contains_key(&key) || source.exists(&path) {
        let loaded = read(source, &path, 10 + PAINT_LIMIT + PLANT_LIMIT).and_then(|bytes| decode_tile(&bytes, &path, key));
        return loaded.map_err(|why| read_failure(&path, why));
    }
    Ok(Delta::default())
}

fn read_failure(path: &str, why: io::Error) -> io::Error {
    io::Error::new(why.kind(), format!("Can't read landscape tile {path}: {why}. Restore the last saved tile or delete the unreadable tile."))
}

fn decode_tile(bytes: &[u8], path: &str, key: CellKey) -> io::Result<Delta> {
    let mut cell = Delta::default();
    let (header, body) = bytes.split_first_chunk::<10>().ok_or_else(invalid)?;
    let (flags, length) = tile_header(header)?;
    let (paint, plants) = body.split_at_checked(length).ok_or_else(invalid)?;
    if plants.len() > PLANT_LIMIT {
        return Err(invalid());
    }
    decode(paint, &mut cell)?;
    decode_plants(plants, path, key, &mut cell)?;
    if Contents::of(&cell) != flags {
        return Err(invalid());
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

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn replace(path: &Path, value: Option<&Delta>) -> io::Result<()> {
    let Some(cell) = value else { return remove(path) };
    let (paint, plants) = (paint(cell), plants(cell));
    if paint.len() > PAINT_LIMIT || plants.len() > PLANT_LIMIT {
        return Err(invalid());
    }
    let flags = [Contents::of(cell).0];
    let length = (paint.len() as u32).to_le_bytes();
    write(path, &[TILE_HEADER.as_slice(), &flags, &length, &paint, &plants].concat())
}

pub(super) fn write_backup(copy: &Path, cells: &[SavingCell]) -> io::Result<()> {
    let parent = copy.parent().ok_or_else(invalid)?;
    fs::create_dir_all(parent)?;
    let staged = copy.with_extension("pending");
    fs::create_dir(&staged)?;
    let written = (|| {
        fs::create_dir(staged.join("before"))?;
        fs::create_dir(staged.join("after"))?;
        let empty = Delta::default();
        for cell in cells {
            let file = name(cell.key, TILE);
            replace(&staged.join("before").join(&file), Some(cell.before.as_deref().unwrap_or(&empty)))?;
            replace(&staged.join("after").join(&file), Some(cell.after.as_deref().unwrap_or(&empty)))?;
        }
        fs::rename(&staged, copy)
    })();
    if written.is_err() { let _ = fs::remove_dir_all(&staged); }
    written
}

pub(super) fn read_backup(copy: &Path) -> io::Result<Vec<SavingCell>> {
    let source = crate::content::DiskSource::with_root(copy);
    let read = |path, key| -> io::Result<Option<Arc<Delta>>> {
        let file = format!("{path}/{}", name(key, TILE));
        let bytes = read(&source, &file, 10 + PAINT_LIMIT + PLANT_LIMIT)?;
        let delta = decode_tile(&bytes, &file, key)?;
        Ok((delta != Delta::default()).then(|| Arc::new(delta)))
    };
    let mut cells = Vec::new();
    for file in fs::read_dir(copy.join("after"))? {
        let file = file?;
        let key = file.file_name().to_str().and_then(|file| key(file, TILE)).filter(|key| valid_key(*key)).ok_or_else(invalid)?;
        cells.push(SavingCell { key, before: read("before", key)?, after: read("after", key)? });
    }
    Ok(cells)
}

/// The old cells stay visible while the journal exists. Removing it is the commit point.
fn begin(directory: &Path, keys: impl Iterator<Item = CellKey>) -> io::Result<Pending> {
    let mut pending = Pending::new();
    for key in keys {
        let tile = directory.join(name(key, TILE));
        let backup = directory.join(previous_name(key));
        let previous = tile.try_exists()?;
        if previous {
            remove(&backup)?;
            if fs::hard_link(&tile, &backup).is_err() {
                write(&backup, &fs::read(&tile)?)?;
            }
        }
        pending.insert(key, previous);
    }
    let entries: Vec<_> = pending.iter().map(|(&key, &previous)| (key, previous)).collect();
    let bytes = serde_json::to_vec(&entries)?;
    if bytes.len() > JOURNAL_LIMIT {
        return Err(invalid());
    }
    write(&directory.join(JOURNAL), &bytes)?;
    Ok(pending)
}

fn finish(directory: &Path, pending: Pending) -> io::Result<()> {
    fs::remove_file(directory.join(JOURNAL))?;
    for (key, previous) in pending {
        if previous {
            let _ = remove(&directory.join(previous_name(key)));
        }
    }
    Ok(())
}

fn restore(directory: &Path, pending: Pending) -> io::Result<()> {
    // Check every backup before changing any of the visible files.
    for (&key, &previous) in &pending {
        if !previous { continue; }
        let path = directory.join(previous_name(key));
        let showing = path.to_string_lossy();
        let mut bytes = Vec::new();
        let read = fs::File::open(&path).and_then(|file| file.take((11 + PAINT_LIMIT + PLANT_LIMIT) as u64).read_to_end(&mut bytes));
        read.and_then(|_| decode_tile(&bytes, &showing, key)).map_err(|why| read_failure(&showing, why))?;
    }
    for (&key, &previous) in &pending {
        let tile = directory.join(name(key, TILE));
        if previous {
            let backup = directory.join(previous_name(key));
            let mut bytes = Vec::new();
            fs::File::open(backup)?.take((11 + PAINT_LIMIT + PLANT_LIMIT) as u64).read_to_end(&mut bytes)?;
            write(&tile, &bytes)?;
        } else {
            remove(&tile)?;
        }
    }
    finish(directory, pending)
}

pub(super) fn recover(directory: &Path, wait: bool) -> io::Result<bool> {
    let journal = directory.join(JOURNAL);
    if !journal.try_exists()? { return Ok(false); }
    let lock = fs::File::options().create(true).truncate(false).read(true).write(true).open(directory.join(LOCK))?;
    if wait {
        lock.lock()?;
    } else if let Err(error) = lock.try_lock() {
        let error = io::Error::from(error);
        if error.kind() == io::ErrorKind::WouldBlock { return Ok(false); }
        return Err(error);
    }
    let file = match fs::File::open(&journal) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    let mut bytes = Vec::new();
    file.take(JOURNAL_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let pending = if bytes.len() > JOURNAL_LIMIT { Err(invalid()) } else { parse_journal(&bytes) }
        .map_err(|why| read_failure(&journal.to_string_lossy(), why))?;
    restore(directory, pending)?;
    Ok(true)
}

pub(super) fn save(shared: &Shared, cells: &[SavingCell], overwrite: &[CellKey]) -> io::Result<Committed> {
    if cells.is_empty() {
        return Ok(Committed::default());
    }
    if shared.directory.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "choose a landscape edit folder"));
    }
    let directory = shared
        .source
        .disk_path(&shared.directory)
        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "read-only landscape"))?;
    if let Some(root) = shared.source.disk_path("") && !physical_path(&directory).starts_with(physical_path(&root)) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "landscape edits must stay in the project"));
    }
    fs::create_dir_all(&directory)?;
    let lock = fs::File::options().create(true).truncate(false).read(true).write(true).open(directory.join(LOCK))?;
    lock.lock()?;
    let previous = pending(&*shared.source, &shared.directory)?;
    if !previous.is_empty() {
        restore(&directory, previous)?;
    }
    let mut conflicts = Vec::new();
    let none = Pending::new();
    for cell in cells.iter().filter(|cell| !overwrite.contains(&cell.key)) {
        let is_same = match load(&*shared.source, &shared.directory, cell.key, &none) {
            Ok(on_disk) => cell.before.as_deref().map_or_else(|| on_disk == Delta::default(), |before| *before == on_disk),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => false,
            Err(error) => return Err(error),
        };
        if !is_same {
            conflicts.push(cell.key);
        }
    }
    if !conflicts.is_empty() {
        return Err(io::Error::other(SaveConflict { directory: shared.directory.clone(), cells: conflicts }));
    }
    let pending = begin(&directory, cells.iter().map(|cell| cell.key))?;
    let mut paths = Vec::with_capacity(cells.len());
    for cell in cells {
        let path = directory.join(name(cell.key, TILE));
        replace(&path, cell.after.as_deref())?;
        paths.push(path);
    }
    finish(&directory, pending)?;
    let stamps = cells.iter().map(|cell| (cell.key, stamp(&*shared.source, &shared.directory, cell.key))).collect();
    Ok(Committed { paths, stamps })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::DiskSource;

    #[test]
    fn an_interrupted_save_keeps_the_previous_stroke_readable_as_a_whole() {
        let root = std::env::temp_dir().join(format!(
            "landscape-transaction-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let dir = root.join("changes");
        let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
        let edits = Edits::open(&store, "changes").unwrap();
        let paint = |vertex, value| Record::Paint { vertex, value: Paint { grass: Some(value), ..Paint::default() } };
        edits.apply(Stroke(vec![paint([-1, 0], 80), paint([0, 0], 90)])).unwrap();
        edits.save().unwrap();

        begin(&dir, [[-1, 0], [0, 0], [1, 0]].into_iter()).unwrap();
        let mut replacement = Delta::default();
        replacement.replace(paint([SIDE, 0], 190));
        replace(&dir.join(name([-1, 0], TILE)), None).unwrap();
        replace(&dir.join(name([1, 0], TILE)), Some(&replacement)).unwrap();
        // The process stopped before replacing the other tile and committing the new stroke.
        let reopened = Edits::open(&store, "changes").unwrap();
        assert_eq!(reopened.paint([-1, 0]).grass, Some(80));
        assert_eq!(reopened.paint([0, 0]).grass, Some(90));
        assert_eq!(reopened.paint([SIDE, 0]), Paint::default());

        reopened.apply(Stroke(vec![paint([0, 0], 100)])).unwrap();
        assert_eq!(reopened.save().unwrap(), [dir.join("0_0.tile")]);
        assert!(!dir.join(JOURNAL).exists());
        let saved = Edits::open(&store, "changes").unwrap();
        assert_eq!(saved.paint([-1, 0]).grass, Some(80));
        assert_eq!(saved.paint([0, 0]).grass, Some(100));
        assert_eq!(saved.paint([SIDE, 0]), Paint::default());
        fs::remove_dir_all(root).unwrap();
    }
}
