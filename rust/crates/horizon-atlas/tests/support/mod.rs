//! Small writers for the files the reference tests need, so that no binary fixture is kept: a
//! PNG, and an Aseprite file with a tilemap layer and a tileset that lives in another file.
//!
//! The Aseprite layout is the one in `docs/ase-file-specs.md` of Aseprite, 32 bit colour only.
#![allow(dead_code)]

use std::io::Write;

use flate2::{Compression, Crc, write::ZlibEncoder};

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let mut crc = Crc::new();
    crc.update(kind);
    crc.update(body);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

/// A PNG of `width` by `height` pixels from RGBA bytes, rows one after the other.
pub fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &header);
    let mut raw = Vec::new();
    for row in rgba.chunks((width * 4) as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    png_chunk(&mut out, b"IDAT", &zlib(&raw));
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn le16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn le32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// One chunk: its size (with the six bytes of the header), its type and its body.
pub fn chunk(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    le32(&mut out, body.len() as u32 + 6);
    le16(&mut out, kind);
    out.extend_from_slice(body);
    out
}

/// A frame of `duration_ms` holding `chunks`.
pub fn frame(duration_ms: u16, chunks: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = chunks.concat();
    let mut out = Vec::new();
    le32(&mut out, 16 + body.len() as u32);
    le16(&mut out, 0xF1FA);
    le16(&mut out, chunks.len() as u16);
    le16(&mut out, duration_ms);
    out.extend_from_slice(&[0, 0]);
    le32(&mut out, chunks.len() as u32);
    out.extend_from_slice(&body);
    out
}

/// A whole file of a canvas `width` by `height`, 32 bit colour.
pub fn file(width: u16, height: u16, frames: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = frames.concat();
    let mut out = Vec::new();
    le32(&mut out, 128 + body.len() as u32);
    le16(&mut out, 0xA5E0);
    le16(&mut out, frames.len() as u16);
    le16(&mut out, width);
    le16(&mut out, height);
    le16(&mut out, 32);
    le32(&mut out, 1);
    out.resize(128, 0);
    out.extend_from_slice(&body);
    out
}

/// The external files chunk, `(id, path)` of each.
pub fn external_files(files: &[(u32, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    le32(&mut body, files.len() as u32);
    body.extend_from_slice(&[0; 8]);
    for (id, path) in files {
        le32(&mut body, *id);
        body.push(1); // an external tileset
        body.extend_from_slice(&[0; 7]);
        le16(&mut body, path.len() as u16);
        body.extend_from_slice(path.as_bytes());
    }
    chunk(0x2008, &body)
}

fn tileset_head(id: u32, flags: u32, count: u32, tile: (u16, u16), name: &str) -> Vec<u8> {
    let mut body = Vec::new();
    le32(&mut body, id);
    le32(&mut body, flags);
    le32(&mut body, count);
    le16(&mut body, tile.0);
    le16(&mut body, tile.1);
    body.extend_from_slice(&1i16.to_le_bytes());
    body.extend_from_slice(&[0; 14]);
    le16(&mut body, name.len() as u16);
    body.extend_from_slice(name.as_bytes());
    body
}

/// A tileset with its tiles in the file, one under another, `rgba` the pixels of all of them.
/// Tile 0 is empty.
pub fn embedded_tileset(id: u32, count: u32, tile: (u16, u16), rgba: &[u8]) -> Vec<u8> {
    assert_eq!(
        rgba.len(),
        (tile.0 as usize * tile.1 as usize * count as usize) * 4
    );
    let mut body = tileset_head(id, 2 | 4, count, tile, "tiles");
    let packed = zlib(rgba);
    le32(&mut body, packed.len() as u32);
    body.extend_from_slice(&packed);
    chunk(0x2023, &body)
}

/// A tileset that is tileset `other_id` of external file `file_id`. Tile 0 is empty.
pub fn linked_tileset(
    id: u32,
    count: u32,
    tile: (u16, u16),
    file_id: u32,
    other_id: u32,
) -> Vec<u8> {
    let mut body = tileset_head(id, 1 | 4, count, tile, "tiles");
    le32(&mut body, file_id);
    le32(&mut body, other_id);
    chunk(0x2023, &body)
}

/// A visible layer of tiles of tileset `tileset`.
pub fn tilemap_layer(name: &str, tileset: u32) -> Vec<u8> {
    let mut body = Vec::new();
    le16(&mut body, 1); // visible
    le16(&mut body, 2); // a tilemap
    le16(&mut body, 0);
    le16(&mut body, 0);
    le16(&mut body, 0);
    le16(&mut body, 0); // normal blend
    body.push(255);
    body.extend_from_slice(&[0; 3]);
    le16(&mut body, name.len() as u16);
    body.extend_from_slice(name.as_bytes());
    le32(&mut body, tileset);
    chunk(0x2004, &body)
}

pub const X_FLIP: u16 = 0x8000;
pub const Y_FLIP: u16 = 0x4000;
pub const ROTATE: u16 = 0x2000;

/// A cel of tiles, `width` by `height` of them, 16 bit each: the id in the low 13 bits and the
/// flips above.
pub fn tilemap_cel(layer: u16, width: u16, height: u16, tiles: &[u16]) -> Vec<u8> {
    assert_eq!(tiles.len(), width as usize * height as usize);
    let mut body = Vec::new();
    le16(&mut body, layer);
    body.extend_from_slice(&0i16.to_le_bytes());
    body.extend_from_slice(&0i16.to_le_bytes());
    body.push(255);
    le16(&mut body, 3); // compressed tilemap
    body.extend_from_slice(&[0; 7]);
    le16(&mut body, width);
    le16(&mut body, height);
    le16(&mut body, 16);
    le32(&mut body, 0x1FFF);
    le32(&mut body, X_FLIP as u32);
    le32(&mut body, Y_FLIP as u32);
    le32(&mut body, ROTATE as u32);
    body.extend_from_slice(&[0; 10]);
    let raw: Vec<u8> = tiles.iter().flat_map(|t| t.to_le_bytes()).collect();
    body.extend_from_slice(&zlib(&raw));
    chunk(0x2005, &body)
}
