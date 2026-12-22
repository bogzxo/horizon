//! Tilemap layers whose tileset is another file, the way Aseprite saves one that is shared:
//! the file lists the other file, the tileset says which tileset of it is meant, and the
//! pictures are found through whatever reads the bytes (a content source, a package, a fetch).
//! The files are written out by `support`, nothing is kept as a binary.

mod support;

use std::cell::RefCell;

use horizon_atlas::{AsepriteFile, Error};
use support::*;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const NOTHING: [u8; 4] = [0; 4];

/// Three tiles of two pixels by two: 0 is empty, 1 is red left and green right, 2 is blue left
/// and white right.
fn terrain() -> Vec<u8> {
    let mut pixels = vec![0u8; 2 * 2 * 4];
    for _ in 0..2 {
        pixels.extend_from_slice(&RED);
        pixels.extend_from_slice(&GREEN);
    }
    for _ in 0..2 {
        pixels.extend_from_slice(&BLUE);
        pixels.extend_from_slice(&WHITE);
    }
    file(
        2,
        2,
        &[frame(100, &[embedded_tileset(0, 3, (2, 2), &pixels)])],
    )
}

/// Two cells of tiles over the terrain, in two frames. The tileset is `tiles.aseprite` next to
/// the map.
fn map(first: [u16; 2], second: [u16; 2]) -> Vec<u8> {
    file(
        4,
        2,
        &[
            frame(
                100,
                &[
                    external_files(&[(0, "tiles.aseprite")]),
                    linked_tileset(0, 3, (2, 2), 0, 0),
                    tilemap_layer("ground", 0),
                    tilemap_cel(0, 2, 1, &first),
                ],
            ),
            frame(100, &[tilemap_cel(0, 2, 1, &second)]),
        ],
    )
}

fn pixel(image: &horizon_atlas::RgbaImage, x: u32, y: u32) -> [u8; 4] {
    image.pixel(x, y).unwrap()
}

#[test]
fn the_tiles_come_out_of_the_other_file() {
    let doc = AsepriteFile::parse_at(map([1, 2], [2, 1]), "art/map.aseprite").unwrap();
    assert_eq!(doc.external_files().len(), 1);
    assert_eq!(doc.external_files()[0].path, "tiles.aseprite");
    let frame = doc
        .render_frame_with_resolver(0, |path: &str| {
            assert_eq!(path, "art/tiles.aseprite");
            Ok::<_, String>(terrain())
        })
        .unwrap();
    assert_eq!((frame.width, frame.height), (4, 2));
    assert_eq!(pixel(&frame, 0, 0), RED);
    assert_eq!(pixel(&frame, 1, 1), GREEN);
    assert_eq!(pixel(&frame, 2, 0), BLUE);
    assert_eq!(pixel(&frame, 3, 1), WHITE);
}

#[test]
fn a_file_used_by_every_frame_is_read_once() {
    let doc = AsepriteFile::parse_at(map([1, 2], [2, 1]), "art/map.aseprite").unwrap();
    let asked = RefCell::new(Vec::new());
    let frames = doc
        .render_frames_with_resolver(|path: &str| {
            asked.borrow_mut().push(path.to_string());
            Ok::<_, String>(terrain())
        })
        .unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(pixel(&frames[0], 0, 0), RED);
    assert_eq!(pixel(&frames[1], 0, 0), BLUE);
    assert_eq!(pixel(&frames[1], 2, 0), RED);
    assert_eq!(*asked.borrow(), vec!["art/tiles.aseprite".to_string()]);
}

#[test]
fn a_flipped_tile_is_turned_round_inside_its_cell() {
    let doc =
        AsepriteFile::parse_at(map([1 | X_FLIP, 2 | Y_FLIP], [0, 1]), "art/map.aseprite").unwrap();
    let frames = doc
        .render_frames_with_resolver(|_: &str| Ok::<_, String>(terrain()))
        .unwrap();
    // Red and green change sides, blue and white stay on theirs when only the rows swap.
    assert_eq!(pixel(&frames[0], 0, 0), GREEN);
    assert_eq!(pixel(&frames[0], 1, 0), RED);
    assert_eq!(pixel(&frames[0], 2, 0), BLUE);
    assert_eq!(pixel(&frames[0], 3, 1), WHITE);
    // Tile 0 is empty, so nothing is drawn where it is.
    assert_eq!(pixel(&frames[1], 0, 0), NOTHING);
    assert_eq!(pixel(&frames[1], 2, 0), RED);
}

#[test]
fn a_file_that_cannot_be_read_is_an_error_that_names_it() {
    let doc = AsepriteFile::parse_at(map([1, 2], [2, 1]), "art/map.aseprite").unwrap();
    let err = doc
        .render_frame_with_resolver(0, |path: &str| Err::<Vec<u8>, _>(format!("{path} is gone")))
        .unwrap_err();
    match err {
        Error::Io(message) => assert!(message.contains("art/tiles.aseprite"), "{message}"),
        other => panic!("expected an i/o error, got {other:?}"),
    }
    // The next try asks again: a failure is not remembered as an empty tileset.
    let again = doc
        .render_frame_with_resolver(0, |_: &str| Ok::<_, String>(terrain()))
        .unwrap();
    assert_eq!(pixel(&again, 0, 0), RED);
}

#[test]
fn a_file_that_is_not_an_aseprite_file_is_an_error() {
    let doc = AsepriteFile::parse_at(map([1, 2], [2, 1]), "art/map.aseprite").unwrap();
    let err = doc
        .render_frame_with_resolver(0, |_: &str| Ok::<_, String>(b"not a file at all".to_vec()))
        .unwrap_err();
    assert!(matches!(
        err,
        Error::InvalidHeader(_) | Error::InvalidMagic(_)
    ));
}

#[test]
fn without_anything_to_read_files_with_the_tiles_is_left_blank() {
    let doc = AsepriteFile::parse_at(map([1, 2], [2, 1]), "art/map.aseprite").unwrap();
    let frame = doc.render_frame(0).unwrap();
    assert_eq!((frame.width, frame.height), (4, 2));
    assert!(frame.pixels.iter().all(|b| *b == 0));
}

#[test]
fn a_file_without_a_path_looks_for_the_other_beside_nothing() {
    let doc = AsepriteFile::parse(map([1, 2], [2, 1])).unwrap();
    let asked = RefCell::new(Vec::new());
    doc.render_frame_with_resolver(0, |path: &str| {
        asked.borrow_mut().push(path.to_string());
        Ok::<_, String>(terrain())
    })
    .unwrap();
    assert_eq!(*asked.borrow(), vec!["tiles.aseprite".to_string()]);
}

#[test]
fn the_tiles_in_the_same_file_need_nothing_to_read() {
    let mut pixels = vec![0u8; 4 * 4];
    pixels.extend_from_slice(&RED.repeat(4));
    let own = file(
        2,
        2,
        &[frame(
            100,
            &[
                embedded_tileset(0, 2, (2, 2), &pixels),
                tilemap_layer("ground", 0),
                tilemap_cel(0, 1, 1, &[1]),
            ],
        )],
    );
    let frame = AsepriteFile::parse(own).unwrap().render_frame(0).unwrap();
    assert!(frame.pixels.chunks_exact(4).all(|p| p == RED.as_slice()));
}

#[cfg(feature = "content")]
mod content {
    use std::collections::HashMap;
    use std::io::{self, Cursor, Read};
    use std::sync::Mutex;

    use horizon_atlas::{
        AtlasBuilder, PagedSpriteSheet, SpriteSheet, SpriteSheetDefinition, find_paged_region,
    };
    use horizon_content::{ContentSource, MemorySource};

    use super::*;

    /// A source whose paths are aliases: what callers ask for is under `bundle/` in storage, and
    /// `resolve_path` says so. Reads are counted by the stored path they actually open.
    struct VirtualSource {
        files: HashMap<String, Vec<u8>>,
        reads: Mutex<Vec<String>>,
    }

    impl VirtualSource {
        fn new(files: &[(&str, Vec<u8>)]) -> Self {
            Self {
                files: files
                    .iter()
                    .map(|(path, bytes)| (Self::stored(path), bytes.clone()))
                    .collect(),
                reads: Mutex::new(Vec::new()),
            }
        }

        fn stored(path: &str) -> String {
            let norm = path.replace('\\', "/");
            if norm.starts_with("bundle/") {
                norm
            } else {
                format!("bundle/{}", norm.trim_start_matches('/'))
            }
        }

        fn reads_of(&self, path: &str) -> usize {
            self.reads
                .lock()
                .unwrap()
                .iter()
                .filter(|read| read.as_str() == path)
                .count()
        }
    }

    impl ContentSource for VirtualSource {
        fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
            let key = Self::stored(path);
            self.reads.lock().unwrap().push(key.clone());
            let bytes = self.files.get(&key).cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("{path}: not found"))
            })?;
            Ok(Box::new(Cursor::new(bytes)))
        }

        fn exists(&self, path: &str) -> bool {
            self.files.contains_key(&Self::stored(path))
        }

        fn dir_exists(&self, _path: &str) -> bool {
            false
        }

        fn enumerate_files(
            &self,
            _directory: &str,
            _pattern: &str,
            _recursive: bool,
        ) -> Vec<String> {
            Vec::new()
        }

        fn enumerate_dirs(&self, _directory: &str) -> Vec<String> {
            Vec::new()
        }

        fn resolve_path(&self, path: &str) -> String {
            Self::stored(path)
        }
    }

    #[test]
    fn the_package_gives_the_other_file() {
        let package = MemorySource::from_entries([
            ("Assets/art/map.aseprite", map([1, 2], [2, 1])),
            ("Assets/art/tiles.aseprite", terrain()),
        ])
        .unwrap();
        let doc = AsepriteFile::open_from_source(&package, "Assets/art/map.aseprite").unwrap();
        let frames = doc.render_frames_from_source(&package).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(pixel(&frames[0], 0, 0), RED);
        assert_eq!(pixel(&frames[0], 2, 0), BLUE);
    }

    #[test]
    fn a_package_without_it_is_an_error() {
        let package =
            MemorySource::from_entries([("Assets/art/map.aseprite", map([1, 2], [2, 1]))]).unwrap();
        let doc = AsepriteFile::open_from_source(&package, "Assets/art/map.aseprite").unwrap();
        assert!(doc.render_frames_from_source(&package).is_err());
    }

    #[test]
    fn virtual_tileset_paths_round_trip_through_the_mount() {
        for authored in ["art/map.aseprite", "bundle/art/map.aseprite"] {
            let source = VirtualSource::new(&[
                (authored, map([1, 2], [2, 1])),
                ("bundle/art/tiles.aseprite", terrain()),
            ]);
            for path in ["art/map.aseprite", "bundle/art/map.aseprite"] {
                assert!(source.exists(path));
                assert_eq!(source.resolve_path(path), "bundle/art/map.aseprite");
                let doc = AsepriteFile::open_from_source(&source, path).unwrap();
                let frames = doc.render_frames_from_source(&source).unwrap();
                assert_eq!(pixel(&frames[0], 0, 0), RED);
                assert_eq!(pixel(&frames[1], 0, 0), BLUE);
            }
            assert_eq!(source.reads_of("bundle/art/map.aseprite"), 2);
            assert_eq!(source.reads_of("bundle/art/tiles.aseprite"), 2);
            assert!(!source.exists("bundle/bundle/art/map.aseprite"));
        }
    }

    #[test]
    fn a_virtual_source_resolves_the_external_tileset_once_for_frames_and_sheets() {
        let source = VirtualSource::new(&[
            ("art/map.aseprite", map([1, 2], [2, 1])),
            ("art/tiles.aseprite", terrain()),
        ]);
        let doc = AsepriteFile::open_from_source(&source, "art/map.aseprite").unwrap();
        assert_eq!(source.reads_of("bundle/art/map.aseprite"), 1);

        let frames = doc.render_frames_from_source(&source).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(pixel(&frames[0], 0, 0), RED);
        assert_eq!(pixel(&frames[0], 2, 0), BLUE);
        assert_eq!(pixel(&frames[1], 0, 0), BLUE);
        assert_eq!(pixel(&frames[1], 2, 0), RED);
        // Every frame of the document used the external file, and it was read once.
        assert_eq!(source.reads_of("bundle/art/tiles.aseprite"), 1);
        assert_eq!(source.reads_of("bundle/art/map.aseprite"), 1);

        // The single-page and paged sheet builders also resolve it through the source, once each.
        let sheet =
            SpriteSheet::from_aseprite_source("map", &doc, AtlasBuilder::default(), &source)
                .unwrap();
        assert_eq!(sheet.frame_size, (4, 2));
        let placed = sheet.page.find("map#frame0").unwrap();
        assert_eq!(
            sheet.page.pixels.pixel(
                placed.region.position.x as u32,
                placed.region.position.y as u32
            ),
            Some(RED)
        );
        assert_eq!(source.reads_of("bundle/art/tiles.aseprite"), 2);

        let paged =
            PagedSpriteSheet::from_aseprite_source("map", &doc, AtlasBuilder::default(), &source)
                .unwrap();
        assert_eq!(paged.frame_size, (4, 2));
        let placed = find_paged_region(&paged.pages, "map#frame0").unwrap();
        assert_eq!(
            paged.pages[placed.page_index].pixels.pixel(
                placed.region.position.x as u32,
                placed.region.position.y as u32
            ),
            Some(RED)
        );
        assert_eq!(source.reads_of("bundle/art/tiles.aseprite"), 3);
    }

    #[test]
    fn a_sheet_definition_reads_the_external_tileset_through_the_source() {
        let definition = r#"
let sheet = {
    images: {
        art: {
            file: "map.aseprite",
            sprites: { map: { x: 0, y: 0, w: 4, h: 2 } }
        }
    }
}
"#;
        let source = VirtualSource::new(&[
            ("art/sheet.hor", definition.as_bytes().to_vec()),
            ("art/map.aseprite", map([1, 2], [2, 1])),
            ("art/tiles.aseprite", terrain()),
        ]);
        let def = SpriteSheetDefinition::open_from_source(&source, "art/sheet.hor").unwrap();
        assert_eq!(source.reads_of("bundle/art/sheet.hor"), 1);

        let sheet =
            SpriteSheet::from_definition_source(&def, AtlasBuilder::default(), &source).unwrap();
        assert!(sheet.sprite("map").is_some());
        assert_eq!(source.reads_of("bundle/art/map.aseprite"), 1);
        assert_eq!(source.reads_of("bundle/art/tiles.aseprite"), 1);

        let paged =
            PagedSpriteSheet::from_definition_source(&def, AtlasBuilder::default(), &source)
                .unwrap();
        assert!(paged.sprite("map").is_some());
        assert_eq!(source.reads_of("bundle/art/map.aseprite"), 2);
        assert_eq!(source.reads_of("bundle/art/tiles.aseprite"), 2);
    }
}
