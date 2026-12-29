//! Reference checks for sprite sheets and atlases, written against the C# `SpriteSheetDefinition`,
//! `TextureAtlas` and `ShrunkCache` and the sheets of the test skins.
//!
//! The sheets in the first half are written out here and read through an in-memory resolver, so
//! they run the same on native and on `wasm32`. The ones that read the test skins need the
//! disk and are native only.

use std::collections::HashMap;

use horizon_atlas::{AtlasBuilder, AtlasImage, RgbaImage, SpriteSheetDefinition, key_for};

fn memory(files: &[(&str, &str)]) -> impl FnMut(&str) -> Result<Vec<u8>, String> + use<> {
    let files: HashMap<String, Vec<u8>> = files
        .iter()
        .map(|(path, text)| ((*path).to_string(), text.as_bytes().to_vec()))
        .collect();
    move |path: &str| {
        files
            .get(path)
            .cloned()
            .ok_or_else(|| format!("{path}: not found"))
    }
}

fn load(path: &str, files: &[(&str, &str)]) -> Result<SpriteSheetDefinition, horizon_atlas::Error> {
    let source = files
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, text)| *text)
        .expect("the sheet being loaded is one of the files");
    SpriteSheetDefinition::load_from_source_with_bytes(path, source, memory(files))
}

const THEMED: &str = r#"
let sheet = {
    images: {
        buttons: {
            file: "buttons.png",
            block: 100,
            themes: { white: 0, dark: 1 },
            states: { hover: 1, pressed: 2 },
            sprites: {
                button: { x: 10, y: 20, w: 8, h: 6, border: 2, content: vec(1, 2, 1, 2) },
                walk: { x: 0, y: 40, w: 4, h: 4, frames: 3, step: vec(10, 0), time: 0.25 }
            }
        }
    }
}
"#;

#[test]
fn states_are_sprites_of_their_own_one_block_further_along() {
    let sheet = load("ui/sprites.hor", &[("ui/sprites.hor", THEMED)]).unwrap();
    let button = sheet.get("button").unwrap();
    assert_eq!(
        (button.x, button.y, button.width, button.height),
        (10, 20, 8, 6)
    );
    assert_eq!(button.border, [2.0; 4]);
    assert_eq!(button.content, [1.0, 2.0, 1.0, 2.0]);
    assert_eq!(button.image_path, "ui/buttons.png");
    let hover = sheet.get("button_hover").unwrap();
    assert_eq!((hover.x, hover.y), (110, 20));
    let pressed = sheet.get("button_pressed").unwrap();
    assert_eq!((pressed.x, pressed.y), (210, 20));
    assert!(sheet.animation("button_hover").is_some());
}

#[test]
fn a_theme_moves_a_sprite_by_its_block_and_an_unknown_one_falls_back_to_the_first() {
    let sheet = load("ui/sprites.hor", &[("ui/sprites.hor", THEMED)]).unwrap();
    assert!(sheet.themes.contains_key("white") && sheet.themes.contains_key("dark"));
    let dark = sheet.resolve("button", Some("dark")).unwrap();
    assert_eq!(dark.x, 110);
    let by_name = sheet.resolve("button@dark", None).unwrap();
    assert_eq!(by_name.x, 110);
    // A state of a theme is both shifts at once.
    assert_eq!(sheet.resolve("button_hover", Some("dark")).unwrap().x, 210);
    // The first theme written is the fallback, and white is block 0.
    assert_eq!(sheet.resolve("button", Some("nobody")).unwrap().x, 10);
    assert_eq!(sheet.resolve("button", None).unwrap().x, 10);
}

#[test]
fn a_frame_is_asked_for_with_a_hash_and_leaves_one_frame_behind() {
    let sheet = load("ui/sprites.hor", &[("ui/sprites.hor", THEMED)]).unwrap();
    let walk = sheet.get("walk").unwrap();
    assert_eq!(walk.frame_count(), 3);
    let second = sheet.resolve("walk#1", None).unwrap();
    assert_eq!((second.x, second.y), (10, 40));
    assert_eq!(second.frames, 1);
    assert_eq!(second.name, "walk#1");
    assert!(sheet.resolve("walk#3", None).is_none());
    assert!(sheet.resolve("missing", None).is_none());
}

#[test]
fn cells_come_off_the_origin_and_the_cell_size() {
    let text = r#"
let sheet = {
    images: {
        grid: {
            file: "grid.png",
            cell: vec(16, 16),
            origin: vec(4, 2),
            sprites: { icon: { cell: vec(2, 1) }, wide: { cell: vec(0, 0), w: 40 } }
        }
    }
}
"#;
    let sheet = load("grid.hor", &[("grid.hor", text)]).unwrap();
    let icon = sheet.get("icon").unwrap();
    assert_eq!((icon.x, icon.y, icon.width, icon.height), (36, 18, 16, 16));
    let wide = sheet.get("wide").unwrap();
    assert_eq!((wide.x, wide.y, wide.width, wide.height), (4, 2, 40, 16));
}

#[test]
fn a_sprite_written_twice_is_an_error() {
    let text = r#"
let sheet = {
    images: {
        a: { file: "a.png", sprites: { same: { x: 0, y: 0, w: 1, h: 1 } } },
        b: { file: "b.png", sprites: { same: { x: 0, y: 0, w: 1, h: 1 } } }
    }
}
"#;
    assert!(load("dup.hor", &[("dup.hor", text)]).is_err());
}

#[test]
fn a_fallback_that_is_not_a_theme_is_an_error() {
    let text = r#"
let sheet = {
    images: {
        a: {
            file: "a.png",
            block: 10,
            themes: { white: 0 },
            fallback: "nobody",
            sprites: { s: { x: 0, y: 0, w: 1, h: 1 } }
        }
    }
}
"#;
    assert!(load("fb.hor", &[("fb.hor", text)]).is_err());
}

#[test]
fn themes_and_states_need_a_block() {
    let themes = r#"
let sheet = { images: { a: { file: "a.png", themes: { white: 0 }, sprites: { s: { x: 0, y: 0, w: 1, h: 1 } } } } }
"#;
    assert!(load("t.hor", &[("t.hor", themes)]).is_err());
    let states = r#"
let sheet = { images: { a: { file: "a.png", states: { hover: 1 }, sprites: { s: { x: 0, y: 0, w: 1, h: 1 } } } } }
"#;
    assert!(load("s.hor", &[("s.hor", states)]).is_err());
}

#[test]
fn an_inherited_sheet_gives_its_sprites_at_the_scale_and_not_its_themes() {
    let base = THEMED;
    let skin = r#"
let sheet = {
    images: {
        own: { file: "own.png", sprites: { badge: { x: 1, y: 2, w: 3, h: 4 }, button: { x: 7, y: 7, w: 2, h: 2 } } }
    },
    inherit: { sheet: "sprites.hor", scale: 3 }
}
"#;
    // The sheet below is found relative to the one that inherits it.
    let skin_files = [("ui/sprites.hor", base), ("ui/skin.hor", skin)];
    let sheet = load("ui/skin.hor", &skin_files).unwrap();
    // What the sheet writes itself wins and keeps its own scale.
    let button = sheet.get("button").unwrap();
    assert_eq!((button.x, button.y), (7, 7));
    assert_eq!(button.scale, 0.0);
    assert_eq!(sheet.get("badge").unwrap().scale, 0.0);
    // What it takes from below comes across at the scale it was given.
    let hover = sheet.get("button_hover").unwrap();
    assert_eq!((hover.x, hover.y), (110, 20));
    assert_eq!(hover.scale, 3.0);
    assert_eq!(sheet.get("walk").unwrap().scale, 3.0);
    // The themes of the sheet below are not this sheet's, but its sprites still know theirs.
    assert!(sheet.themes.is_empty());
    assert_eq!(sheet.resolve("button_hover", Some("dark")).unwrap().x, 210);
    assert!(sheet.animation("walk").is_some());
}

#[test]
fn an_inherited_sheet_gives_its_animations_and_a_local_one_of_the_same_name_wins() {
    let base = r#"
let sheet = {
    images: {
        art: {
            file: "art.png",
            sprites: {
                walk: { x: 0, y: 0, w: 4, h: 4, frames: 3, step: vec(4, 0), time: 0.25 },
                spin: { x: 0, y: 8, w: 4, h: 4, frames: 4, step: vec(4, 0), time: 0.5 }
            }
        }
    }
}
"#;
    let skin = r#"
let sheet = {
    images: {
        own: {
            file: "own.png",
            sprites: {
                walk: { x: 1, y: 2, w: 8, h: 8, frames: 2, time: 0.1 }
            }
        }
    },
    inherit: { sheet: "base.hor", scale: 2 }
}
"#;
    let sheet = load(
        "ui/skin.hor",
        &[("ui/base.hor", base), ("ui/skin.hor", skin)],
    )
    .unwrap();
    // A local sprite and its animation win over the inherited ones of the same name.
    let walk = sheet.animation("walk").unwrap();
    assert_eq!((walk.frames, walk.frame_time_seconds), (2, 0.1));
    assert_eq!(sheet.get("walk").unwrap().frames, 2);
    // An animation the sheet does not write itself comes across with its frames and time, and
    // the inherited sprite is at the scale the inheritance gives it.
    let spin = sheet.animation("spin").unwrap();
    assert_eq!((spin.frames, spin.frame_time_seconds), (4, 0.5));
    assert_eq!(spin.step, (4, 0));
    assert_eq!(sheet.get("spin").unwrap().scale, 2.0);
    let second = sheet.resolve("spin#1", None).unwrap();
    assert_eq!((second.x, second.y, second.frames), (4, 8, 1));
}

#[test]
fn add_missing_takes_missing_sprites_animations_and_themes_but_keeps_local_ones() {
    let base = load("ui/base.hor", &[("ui/base.hor", THEMED)]).unwrap();
    let local_text = r#"
let sheet = {
    images: {
        own: {
            file: "own.png",
            block: 10,
            themes: { gold: 0 },
            sprites: {
                button: { x: 1, y: 2, w: 3, h: 4, frames: 2, time: 0.5 },
                badge: { x: 5, y: 6, w: 7, h: 8 }
            }
        }
    }
}
"#;
    let mut local = load("ui/local.hor", &[("ui/local.hor", local_text)]).unwrap();
    local.add_missing(&base);

    // The local sprite and animation of a name stay; missing ones are taken from the other sheet.
    let button = local.get("button").unwrap();
    assert_eq!(
        (button.x, button.y, button.width, button.height),
        (1, 2, 3, 4)
    );
    assert_eq!(local.animation("button").unwrap().frames, 2);
    assert_eq!(local.animation("button").unwrap().frame_time_seconds, 0.5);
    let walk = local.get("walk").unwrap();
    assert_eq!((walk.x, walk.y, walk.width, walk.height), (0, 40, 4, 4));
    let walk_anim = local.animation("walk").unwrap();
    assert_eq!((walk_anim.frames, walk_anim.frame_time_seconds), (3, 0.25));
    // The themes of the other sheet come across, as in C# `AddMissing`.
    assert!(local.themes.contains_key("gold"));
    assert!(local.themes.contains_key("white") && local.themes.contains_key("dark"));
    // An added sprite still knows the themes of the sheet it came from; a local one keeps its own.
    assert_eq!(local.resolve("walk", Some("dark")).unwrap().x, 100);
    assert_eq!(local.resolve("button", Some("dark")).unwrap().x, 1);
    // Asking for the same missing things again changes nothing.
    let before = local.clone();
    local.add_missing(&base);
    assert_eq!(local.get("walk"), before.get("walk"));
    assert_eq!(local.animation("walk"), before.animation("walk"));
}

#[test]
fn inheriting_in_a_circle_or_from_nothing_is_an_error() {
    let a = r#"
let sheet = { images: { x: { file: "x.png", sprites: { a: { x: 0, y: 0, w: 1, h: 1 } } } }, inherit: "b.hor" }
"#;
    let b = r#"
let sheet = { images: { y: { file: "y.png", sprites: { b: { x: 0, y: 0, w: 1, h: 1 } } } }, inherit: "a.hor" }
"#;
    let circle = load("ui/a.hor", &[("ui/a.hor", a), ("ui/b.hor", b)]);
    assert!(circle.is_err());
    let alone = load("ui/a.hor", &[("ui/a.hor", a)]);
    assert!(alone.is_err());
    let itself = r#"
let sheet = { images: { x: { file: "x.png", sprites: { a: { x: 0, y: 0, w: 1, h: 1 } } } }, inherit: "a.hor" }
"#;
    assert!(load("ui/a.hor", &[("ui/a.hor", itself)]).is_err());
}

#[test]
fn a_sheet_that_is_not_a_sheet_is_an_error() {
    assert!(load("n.hor", &[("n.hor", "let other = 1")]).is_err());
    let no_images = "let sheet = { inherit: \"x.hor\" }";
    assert!(load("n.hor", &[("n.hor", no_images)]).is_err());
}

fn solid(width: u32, height: u32, rgba: [u8; 4]) -> RgbaImage {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        pixels.extend_from_slice(&rgba);
    }
    RgbaImage::new(width, height, pixels).unwrap()
}

#[test]
fn key_for_names_a_part_by_where_it_is_cut_from() {
    assert_eq!(key_for("a/b.png", 1, 2, 3, 4, None), "a/b.png|1,2,3,4");
    assert_eq!(
        key_for("a/b.aseprite", 1, 2, 3, 4, Some("blue")),
        "a/b.aseprite|blue|1,2,3,4"
    );
}

#[test]
fn recolour_runs_over_every_part_before_it_is_placed() {
    let images = vec![
        AtlasImage::new("red", solid(3, 3, [200, 10, 20, 255])),
        AtlasImage::new("green", solid(2, 2, [1, 120, 3, 255])),
    ];
    // Swap red and blue.
    let page = AtlasBuilder::new(16, 16)
        .padding(0)
        .trim(false)
        .recolour(|pixels| {
            for px in pixels.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        })
        .build(images)
        .unwrap();
    let red = page.find("red").unwrap().region;
    let at = page
        .pixels
        .pixel(red.position.x as u32, red.position.y as u32)
        .unwrap();
    assert_eq!(at, [20, 10, 200, 255]);
    let green = page.find("green").unwrap().region;
    let at = page
        .pixels
        .pixel(green.position.x as u32, green.position.y as u32)
        .unwrap();
    assert_eq!(at, [3, 120, 1, 255]);
}

#[test]
fn placements_come_back_in_the_order_the_parts_went_in() {
    let names = ["small", "huge", "medium", "tiny", "wide"];
    let sizes = [(4, 4), (12, 12), (8, 6), (2, 2), (14, 3)];
    let images = names
        .iter()
        .zip(sizes)
        .map(|(name, (w, h))| AtlasImage::new(*name, solid(w, h, [9, 9, 9, 255])))
        .collect();
    let page = AtlasBuilder::new(64, 64)
        .padding(1)
        .trim(false)
        .build(images)
        .unwrap();
    let got: Vec<&str> = page.placements.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(got, names);
    // And no two parts overlap.
    for (i, a) in page.placements.iter().enumerate() {
        for b in &page.placements[i + 1..] {
            let (ar, br) = (a.region, b.region);
            let apart = ar.position.x + ar.size.x <= br.position.x
                || br.position.x + br.size.x <= ar.position.x
                || ar.position.y + ar.size.y <= br.position.y
                || br.position.y + br.size.y <= ar.position.y;
            assert!(apart, "{} overlaps {}", a.name, b.name);
        }
    }
}

#[test]
fn shrinking_keeps_the_longest_side_at_most_and_the_colour_of_a_solid_part() {
    let big = solid(40, 20, [30, 60, 90, 255]);
    let small = big.shrink_to_fit(10).unwrap();
    assert_eq!((small.width, small.height), (10, 5));
    assert_eq!(small.pixel(3, 2), Some([30, 60, 90, 255]));
    // Already small enough, or asked for no limit: untouched.
    assert_eq!(big.shrink_to_fit(40).unwrap(), big);
    assert_eq!(big.shrink_to_fit(0).unwrap(), big);
}

#[cfg(not(target_arch = "wasm32"))]
mod assets {
    use super::*;
    use std::path::PathBuf;

    fn skins() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Horizon.Testing/Assets/examples/skins")
    }

    fn open(sheet: &str) -> SpriteSheetDefinition {
        let path = skins().join(sheet);
        let path = path.to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&path).unwrap();
        SpriteSheetDefinition::load_from_source_with_bytes(&path, &text, |p: &str| {
            std::fs::read(p).map_err(|e| format!("{p}: {e}"))
        })
        .unwrap()
    }

    #[test]
    fn buttons_are_layers_and_states() {
        let sheet = open("blocks/sprites.hor");
        assert!(sheet.themes.contains_key("blue"));
        let button = sheet.get("button").unwrap();
        assert_eq!(
            (button.x, button.y, button.width, button.height),
            (1, 1, 24, 18)
        );
        assert_eq!(button.border, [4.0, 4.0, 4.0, 6.0]);
        // The states follow the art by one block of 128 pixels each.
        assert_eq!(sheet.get("button_hover").unwrap().x, 1 + 128);
        assert_eq!(sheet.get("button_pressed").unwrap().x, 1 + 2 * 128);
        assert_eq!(sheet.get("button_selected").unwrap().x, 1 + 3 * 128);
        // A theme is a layer of the file, an unknown one is the fallback layer.
        let blue = sheet.resolve("button", Some("blue")).unwrap();
        assert_eq!(blue.layer.as_deref(), Some("blue"));
        let unknown = sheet.resolve("button", Some("not-a-theme")).unwrap();
        assert_eq!(unknown.layer.as_deref(), Some("blue"));
        let other = sheet.themes.keys().find(|t| *t != "blue").cloned().unwrap();
        let themed = sheet.resolve("button", Some(&other)).unwrap();
        assert_eq!(themed.layer.as_deref(), Some(other.as_str()));
        // An image that says white is its fallback stands in with that for a theme it hasn't got.
        let check = sheet.resolve("check_on", Some("yellow")).unwrap();
        assert_eq!(check.layer.as_deref(), Some("white"));
    }

    #[test]
    fn frames_follow_each_other_or_are_where_the_sheet_says() {
        let sheet = open("blocks/sprites.hor");
        // Written by its cell, four frames side by side.
        let star = sheet.get("star").unwrap();
        assert_eq!((star.x, star.y, star.width, star.height), (0, 16, 16, 16));
        assert_eq!(star.frame_count(), 4);
        assert_eq!(star.frame_at(3), (48, 16));
        // Written by a function of the sheet: as it sits, down, further down and back.
        let pad = sheet.get("pad_b").unwrap();
        assert_eq!(pad.frame_count(), 4);
        let frames: Vec<_> = (0..4).map(|i| pad.frame_at(i)).collect();
        assert_eq!(frames, [(48, 32), (64, 32), (80, 32), (64, 32)]);
        assert_eq!(sheet.get("pad_b_pressed").unwrap().x, 64);
    }

    #[test]
    fn patches_is_its_own_art_over_blocks_at_three_times() {
        let blocks = open("blocks/sprites.hor");
        let patches = open("patches/sprites.hor");
        assert!(patches.themes.contains_key("wood"));
        assert!(!patches.themes.contains_key("blue"));
        // Its own sprite, as written in its sheet.
        let button = patches.get("button").unwrap();
        assert_eq!(
            (button.x, button.y, button.width, button.height),
            (1, 1, 16, 12)
        );
        assert_eq!(button.scale, 0.0);
        assert_eq!(
            patches
                .resolve("button", Some("blue"))
                .unwrap()
                .layer
                .as_deref(),
            Some("wood")
        );
        // Everything of Blocks is there, and what it did not replace is at three times.
        for name in blocks.sprites.keys() {
            assert!(patches.get(name).is_some(), "{name} is missing");
        }
        assert!(patches.sprites.values().any(|s| s.scale == 3.0));
    }

    #[test]
    fn a_part_of_a_file_is_cut_shrunk_and_read_back_from_the_cache() {
        let file = skins().join("blocks/buttons.aseprite");
        let dir = std::env::temp_dir().join(format!("horizon-atlas-ref-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cut = |dir: &std::path::Path| {
            AtlasImage::from_file_part(
                "button",
                &file,
                Some([1, 1, 24, 18]),
                Some("blue"),
                16,
                Some(dir),
            )
            .unwrap()
        };
        let first = cut(&dir);
        assert!(first.image.width.max(first.image.height) <= 16);
        let second = cut(&dir);
        assert_eq!(first, second);
        // Without a cache directory the same part comes out the same.
        let bare = AtlasImage::from_file_part(
            "button",
            &file,
            Some([1, 1, 24, 18]),
            Some("blue"),
            16,
            None,
        )
        .unwrap();
        assert_eq!(first, bare);
        // The cache holds only the files it wrote, so take them away one by one.
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
        let _ = std::fs::remove_dir(&dir);
    }
}
