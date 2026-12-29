use super::*;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

// A .hor suffix would make the project scanner compile these records as scripts.
const TEXT: &str = ".plants";
const PAINT: &str = ".paint";
const HEADER: &[u8] = b"HPNT\x01";

fn name([x, z]: CellKey, suffix: &str) -> String {
    format!("{x}_{z}{suffix}")
}

pub fn keys(source: &dyn ContentSource, directory: &str) -> BTreeSet<CellKey> {
    let mut keys = BTreeSet::new();
    for path in source.enumerate_files(directory, "*", false) {
        let file = path.rsplit(['/', '\\']).next().unwrap();
        for suffix in [TEXT, PAINT] {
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

pub fn load(source: &dyn ContentSource, directory: &str, key: CellKey) -> io::Result<Delta> {
    let mut cell = Delta::default();
    if directory.is_empty() {
        return Ok(cell);
    }
    if key.iter().any(|v| v.unsigned_abs() > 1_000_000) {
        return Err(invalid());
    }
    for suffix in [TEXT, PAINT] {
        let path = format!("{directory}/{}", name(key, suffix));
        if !source.exists(&path) {
            continue;
        }
        let mut bytes = Vec::new();
        let limit = if suffix == TEXT { 16 << 20 } else { 64 << 10 };
        source.open_read(&path)?.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(invalid());
        }
        if suffix == PAINT {
            decode(&bytes, &mut cell)?;
        } else {
            for (i, line) in std::str::from_utf8(&bytes).map_err(|_| invalid())?.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let error = || {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{path} line {} has an invalid or duplicate plant", i + 1))
                };
                let record = parse(line).ok_or_else(error)?;
                if record.cell() != key
                    || !matches!(cell.replace(record), Record::Remove { original: None, .. } | Record::Add { plant: None, .. })
                {
                    return Err(error());
                }
            }
        }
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
    old: Option<&Delta>,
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
    let empty = Delta::default();
    let (old, new) = (old.unwrap_or(&empty), new.unwrap_or(&empty));
    for suffix in [TEXT, PAINT] {
        let path = directory.join(name(key, suffix));
        let bytes = if suffix == TEXT {
            if old.removed == new.removed && old.added == new.added {
                continue;
            }
            (!new.added.is_empty() || !new.removed.is_empty()).then(|| plants(new))
        } else {
            if old.paint == new.paint {
                continue;
            }
            (!new.paint.is_empty()).then(|| paint(new))
        };
        if let Some(bytes) = bytes {
            if bytes.len() > 16 << 20 {
                return Err(invalid());
            }
            write(&path, &bytes)?;
        } else if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
        paths.push(path);
    }
    Ok(())
}
