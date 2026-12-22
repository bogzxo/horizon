//! `SpriteSheet.LoadSpriteSheetFromDirectory` and `SpriteSheetAnimationManager`, the sprites of
//! `SpritesExample` in C#: a folder with a `definition.hor` and a picture, and animations that
//! count along it. The seeds are fixed, so what the fuzz does is the same on every run.

mod support;

use std::collections::HashMap;

use glam::Vec2;
use horizon_atlas::{
    GridAnimationManager, GridSheetDefinition, GridSpriteSheet, MissingAnimation, load_grid_sheet,
};
use support::png;

const DEFINITION: &str = r#"
let sprite = {
    sprite_file: "blob.png",
    sprite_size: { w: 16, h: 16 },
    grid_size: { w: 4, h: 3 },
    animations: {
        idle: { x: 0, y: 0, length: 4, time: 0.18 },
        hop: { x: 0, y: 1, length: 6 },
        wide: { x: 1, y: 2, length: 2, time: 0.5, span: 1 },
        still: { x: 3, y: 0 },
        skipped: 5
    }
};
"#;

/// A picture of 64 by 48 whose cells are told apart by their red.
fn picture() -> Vec<u8> {
    let mut rgba = Vec::new();
    for y in 0..48u32 {
        for x in 0..64u32 {
            rgba.extend_from_slice(&[(x / 16 + y / 16 * 4) as u8 * 10, 0, 0, 255]);
        }
    }
    png(64, 48, &rgba)
}

fn folder(definition: &str) -> impl FnMut(&str) -> Result<Vec<u8>, String> + use<> {
    let files: HashMap<&'static str, Vec<u8>> = HashMap::from([
        (
            "sprites/blob/definition.hor",
            definition.as_bytes().to_vec(),
        ),
        ("sprites/blob/blob.png", picture()),
    ]);
    move |path: &str| {
        files
            .get(path)
            .cloned()
            .ok_or_else(|| format!("{path}: not found"))
    }
}

fn load(seed: u64) -> (GridSpriteSheet, GridAnimationManager) {
    load_grid_sheet(
        "sprites/blob",
        "definition.hor",
        Some(seed),
        folder(DEFINITION),
    )
    .unwrap()
}

#[test]
fn the_definition_says_what_the_picture_is_and_where_the_animations_start() {
    let def = GridSheetDefinition::parse(DEFINITION).unwrap();
    assert_eq!(def.sprite_file, "blob.png");
    assert!(def.names_sprite_file);
    assert_eq!(def.sprite_size, Vec2::new(16.0, 16.0));
    assert_eq!(def.grid_size, Vec2::new(4.0, 3.0));
    // The one that is not an object is left out, the order is the order written.
    let names: Vec<_> = def.animations.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["idle", "hop", "wide", "still"]);
    assert_eq!(def.animations[0].time, 0.18);
    assert_eq!(def.animations[1].time, 0.1);
    assert_eq!(def.animations[3].length, 1);
    assert_eq!(def.animations[2].span, 1);
}

fn error_of(source: &str) -> String {
    match GridSheetDefinition::parse(source) {
        Ok(def) => panic!("expected an error, got {def:?}"),
        Err(error) => error.to_string(),
    }
}

/// A definition with everything in it, for the checks below to take one thing out of.
fn with(sprite_size: &str, grid_size: &str, animations: &str) -> String {
    let mut fields = vec!["sprite_file: \"a.png\"".to_string()];
    for (key, value) in [
        ("sprite_size", sprite_size),
        ("grid_size", grid_size),
        ("animations", animations),
    ] {
        if !value.is_empty() {
            fields.push(format!("{key}: {value}"));
        }
    }
    format!("let sprite = {{ {} }}", fields.join(", "))
}

const SIZE: &str = "{ w: 8, h: 8 }";

#[test]
fn every_required_field_missing_is_an_error_that_names_it() {
    assert!(error_of(&with("", SIZE, "{}")).contains("sprite.sprite_size is missing"));
    assert!(error_of(&with(SIZE, "", "{}")).contains("sprite.grid_size is missing"));
    assert!(error_of(&with(SIZE, SIZE, "")).contains("sprite.animations is missing"));
    // The path of the file is in front, `definition.hor` for one parsed without a path. Every
    // `Error::Io` of the crate displays as `i/o error: {message}` (`Error`'s `Display`), so the
    // path comes right after that, and nothing else sits between them.
    assert!(error_of(&with(SIZE, SIZE, "")).starts_with("i/o error: definition.hor: sprite."));
    assert!(error_of("let other = 1").contains("no 'sprite' object"));
    assert!(error_of("let sprite = 3").contains("'sprite' is not an object"));
}

#[test]
fn a_size_with_a_side_missing_or_not_a_number_is_an_error_that_names_it() {
    assert!(error_of(&with("{ h: 8 }", SIZE, "{}")).contains("sprite.sprite_size.w is missing"));
    assert!(error_of(&with(SIZE, "{ w: 4 }", "{}")).contains("sprite.grid_size.h is missing"));
    assert!(error_of(&with(SIZE, "{}", "{}")).contains("sprite.grid_size.w is missing"));
    assert!(
        error_of(&with("{ w: \"wide\", h: 8 }", SIZE, "{}"))
            .contains("sprite.sprite_size.w is not a number")
    );
    assert!(
        error_of(&with(SIZE, "{ w: 4, h: true }", "{}"))
            .contains("sprite.grid_size.h is not a number")
    );
}

#[test]
fn a_field_of_the_wrong_kind_is_an_error_even_where_c_sharp_skips_it() {
    assert!(error_of(&with("8", SIZE, "{}")).contains("sprite.sprite_size is not an object"));
    assert!(error_of(&with(SIZE, "16", "{}")).contains("sprite.grid_size is not an object"));
    assert!(error_of(&with(SIZE, SIZE, "[1, 2]")).contains("sprite.animations is not an object"));
    assert!(error_of(&with(SIZE, SIZE, "\"none\"")).contains("sprite.animations is not an object"));
}

#[test]
fn an_animation_that_is_wrong_says_which_and_what() {
    let no_x = with(SIZE, SIZE, "{ idle: { y: 0 } }");
    assert!(error_of(&no_x).contains("sprite.animations.idle.x is missing"));
    let no_y = with(SIZE, SIZE, "{ ok: { x: 0, y: 0 }, hop: { x: 1 } }");
    assert!(error_of(&no_y).contains("sprite.animations.hop.y is missing"));
    let bad_y = with(SIZE, SIZE, "{ hop: { x: 1, y: \"down\" } }");
    assert!(error_of(&bad_y).contains("sprite.animations.hop.y is not a number"));
    let bad_length = with(SIZE, SIZE, "{ hop: { x: 0, y: 0, length: \"four\" } }");
    assert!(error_of(&bad_length).contains("sprite.animations.hop.length is not a number"));
}

#[test]
fn a_definition_that_does_not_read_is_an_error() {
    assert!(error_of("let sprite = {").contains("definition.hor: malformed sprite definition"));
}

#[test]
fn explicit_empty_values_are_valid_and_omissions_are_not() {
    // Written out, a sheet of one picture with nothing to play and no grid.
    let def = GridSheetDefinition::parse(&with(SIZE, "{ w: 0, h: 0 }", "{}")).unwrap();
    assert_eq!(def.grid_size, Vec2::ZERO);
    assert!(def.animations.is_empty());
    // An animation that is not an object is left out, as in C#, and the rest stand.
    let def =
        GridSheetDefinition::parse(&with(SIZE, SIZE, "{ nope: 5, a: { x: 1, y: 2 } }")).unwrap();
    let names: Vec<_> = def.animations.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["a"]);
    // The things that have a default, as in C#: the picture, the length, the time and the span.
    let def = GridSheetDefinition::parse(r#"let sprite = { sprite_size: { w: 8, h: 8 }, grid_size: { w: 1, h: 1 }, animations: { a: { x: 0, y: 0, time: "slow", span: "wide" } } }"#).unwrap();
    assert_eq!(def.sprite_file, "spritesheet.png");
    assert!(!def.names_sprite_file);
    let a = &def.animations[0];
    assert_eq!((a.length, a.time, a.span), (1, 0.1, 0));
}

#[test]
fn the_loader_names_the_file_of_a_definition_that_is_wrong() {
    let read = |path: &str| {
        if path == "sprites/blob/definition.hor" {
            Ok(with(SIZE, "", "{}").into_bytes())
        } else {
            Err(format!("{path}: not found"))
        }
    };
    let error = load_grid_sheet("sprites/blob", "definition.hor", None, read)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("sprites/blob/definition.hor: sprite.grid_size is missing"),
        "{error}"
    );
}

#[test]
fn a_folder_loads_into_a_sheet_and_a_manager() {
    let (sheet, manager) = load(1);
    assert_eq!((sheet.width(), sheet.height()), (64, 48));
    assert!(sheet.is_valid());
    assert_eq!(sheet.sprite_size, Vec2::new(16.0, 16.0));
    assert_eq!(sheet.single_sprite_size, Vec2::new(0.25, 16.0 / 48.0));
    assert_eq!(manager.len(), 4);
    assert_eq!(manager.frame_count("idle"), 4);
    assert_eq!(manager.frame_count("hop"), 6);
    assert_eq!(manager.frame_count("nobody"), 0);
    let (first, index) = manager.frame("wide").unwrap();
    assert_eq!(
        (first.position, first.span, index),
        (Vec2::new(1.0, 2.0), 1, 0)
    );
    assert_eq!(first.size, Vec2::new(16.0, 16.0));
}

#[test]
fn a_folder_that_is_missing_something_is_an_error() {
    let no_definition = |_: &str| Err::<Vec<u8>, _>("not found".to_string());
    assert!(load_grid_sheet("nowhere", "definition.hor", None, no_definition).is_err());
    let only_definition = |path: &str| {
        if path.ends_with("definition.hor") {
            Ok(DEFINITION.as_bytes().to_vec())
        } else {
            Err("not found".to_string())
        }
    };
    assert!(load_grid_sheet("sprites/blob", "definition.hor", None, only_definition).is_err());
    let not_a_picture = |path: &str| {
        Ok(if path.ends_with("definition.hor") {
            DEFINITION.as_bytes().to_vec()
        } else {
            b"this is not a png".to_vec()
        })
    };
    assert!(load_grid_sheet("sprites/blob", "definition.hor", None, not_a_picture).is_err());
}

#[test]
fn the_same_seed_gives_the_same_fuzz_and_another_gives_another() {
    let fuzz = |m: &GridAnimationManager| m.iter().map(|(_, a)| a.fuzz).collect::<Vec<_>>();
    let (_, a) = load(42);
    let (_, b) = load(42);
    let (_, c) = load(43);
    assert_eq!(fuzz(&a), fuzz(&b));
    assert_ne!(fuzz(&a), fuzz(&c));
    for f in fuzz(&a).into_iter().chain(fuzz(&c)) {
        assert!((0.8..=1.0).contains(&f), "{f}");
    }
    // The unseeded constructor is different from one manager to the next.
    let one = GridAnimationManager::new(Vec2::splat(8.0));
    let two = GridAnimationManager::new(Vec2::splat(8.0));
    let mut one = one;
    let mut two = two;
    one.add_animation("a", Vec2::ZERO, 2, 0.1, None, 0);
    two.add_animation("a", Vec2::ZERO, 2, 0.1, None, 0);
    assert_ne!(
        one.animation("a").unwrap().fuzz,
        two.animation("a").unwrap().fuzz
    );
}

fn plain(frames: u32, time: f32) -> GridAnimationManager {
    let mut m = GridAnimationManager::with_seed(Vec2::splat(16.0), 0);
    assert!(m.add_animation_with_fuzz("walk", Vec2::new(0.0, 1.0), frames, time, None, 0, 1.0));
    m
}

#[test]
fn time_that_goes_over_a_frame_is_carried_into_the_next() {
    let mut m = plain(4, 0.1);
    // Nine updates of 0.03: the first frame change comes at 0.12, with 0.02 left over, and the
    // next at 0.11 of what is left.
    let mut seen = Vec::new();
    for _ in 0..9 {
        m.update(0.03);
        seen.push(m.animation("walk").unwrap().index);
    }
    assert_eq!(seen, [0, 0, 0, 1, 1, 1, 2, 2, 2]);
    let timer = m.animation("walk").unwrap().timer;
    assert!((timer - 0.07).abs() < 1e-4, "{timer}");
}

#[test]
fn a_long_update_moves_it_along_as_many_frames_as_it_took_and_wraps() {
    let mut m = plain(4, 0.1);
    m.update(0.55);
    let a = m.animation("walk").unwrap();
    assert_eq!(a.index, 1); // five frames over four
    assert!((a.timer - 0.05).abs() < 1e-5);
}

#[test]
fn the_fuzz_scales_the_time_that_passes() {
    let mut m = GridAnimationManager::with_seed(Vec2::splat(16.0), 0);
    m.add_animation_with_fuzz("slow", Vec2::ZERO, 8, 0.1, None, 0, 0.8);
    m.add_animation_with_fuzz("fast", Vec2::ZERO, 8, 0.1, None, 0, 1.0);
    m.update(0.1);
    assert_eq!(m.animation("slow").unwrap().index, 0);
    assert_eq!(m.animation("fast").unwrap().index, 1);
}

#[test]
fn a_frame_time_of_nothing_moves_one_frame_every_update() {
    let mut m = plain(3, 0.0);
    m.update(0.016);
    assert_eq!(m.animation("walk").unwrap().index, 1);
    m.update(0.016);
    m.update(0.016);
    assert_eq!(m.animation("walk").unwrap().index, 0);
    assert_eq!(m.animation("walk").unwrap().timer, 0.0);
}

#[test]
fn an_animation_without_frames_stays_on_the_first() {
    let mut m = plain(0, 0.1);
    m.update(1.0);
    assert_eq!(m.animation("walk").unwrap().index, 0);
    assert_eq!(m.increment_frame("walk"), Ok((true, 0)));
    assert_eq!(m.set_frame("walk", 3, false), Ok(true));
}

#[test]
fn turning_the_animation_off_leaves_the_frames_to_the_caller() {
    let mut m = plain(4, 0.1);
    m.animate_frames = false;
    m.update(5.0);
    assert_eq!(m.animation("walk").unwrap().index, 0);
    assert_eq!(m.set_frame("walk", 2, false), Ok(false));
    assert_eq!(m.animation("walk").unwrap().index, 2);
    assert_eq!(m.set_frame("walk", 0, true), Ok(true)); // counted from the end, 3 of 0..3
    assert_eq!(m.animation("walk").unwrap().index, 3);
    m.animate_frames = true;
    m.enabled = false;
    m.update(5.0);
    assert_eq!(m.animation("walk").unwrap().index, 3);
}

#[test]
fn incrementing_says_when_it_went_round() {
    let mut m = plain(3, 0.1);
    assert_eq!(m.increment_frame("walk"), Ok((false, 1)));
    assert_eq!(m.increment_frame("walk"), Ok((false, 2)));
    assert_eq!(m.increment_frame("walk"), Ok((true, 0)));
    assert_eq!(
        m.increment_frame("nobody"),
        Err(MissingAnimation("nobody".to_string()))
    );
    assert!(m.set_frame("nobody", 0, false).is_err());
}

#[test]
fn an_animation_added_twice_keeps_the_first() {
    let mut m = plain(4, 0.1);
    assert!(!m.add_animation("walk", Vec2::new(9.0, 9.0), 99, 9.0, None, 0));
    let (first, _) = m.frame("walk").unwrap();
    assert_eq!(first.position, Vec2::new(0.0, 1.0));
    assert_eq!(m.frame_count("walk"), 4);
}

#[test]
fn a_name_there_is_no_animation_by_is_noted_once() {
    let mut m = plain(4, 0.1);
    assert_eq!(m.frame_or_default("ghost").1, 0);
    assert!(!m.note_missing("ghost"));
    assert_eq!(m.frame_count_or_zero("phantom"), 0);
    let mut names: Vec<_> = m.missing_names().collect();
    names.sort();
    assert_eq!(names, ["ghost", "phantom"]);
}

#[test]
fn frames_follow_each_other_to_the_right_and_a_span_makes_them_wider() {
    let (sheet, mut manager) = load(9);
    let wide = manager.animation("wide").unwrap().clone();
    assert_eq!(
        wide.current_pixel_rect(),
        (Vec2::new(16.0, 32.0), Vec2::new(48.0, 48.0))
    );
    assert_eq!(
        wide.first_frame.pixel_rect(1),
        (Vec2::new(48.0, 32.0), Vec2::new(80.0, 48.0))
    );
    let regions = sheet.frame_regions(&wide);
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[1].position, Vec2::new(48.0, 32.0));
    assert_eq!(regions[1].size, Vec2::new(32.0, 16.0));
    let (min, max) = sheet.frame_uv(&wide);
    assert_eq!(min, Vec2::new(0.25, 32.0 / 48.0));
    assert_eq!(max, Vec2::new(0.75, 1.0));
    manager.set_frame("hop", 2, false).unwrap();
    let hop = manager.animation("hop").unwrap();
    assert_eq!(hop.current_pixel_rect().0, Vec2::new(32.0, 16.0));
}

#[test]
fn the_cells_of_the_picture_are_where_the_animations_say() {
    let (sheet, manager) = load(3);
    let idle = manager.animation("idle").unwrap();
    let (min, _) = idle.first_frame.pixel_rect(2);
    // The third cell of the first row is cell 2 of the grid, 20 of red.
    assert_eq!(
        sheet.image.pixel(min.x as u32, min.y as u32),
        Some([20, 0, 0, 255])
    );
    let hop = manager.animation("hop").unwrap();
    let (min, _) = hop.first_frame.pixel_rect(0);
    assert_eq!(
        sheet.image.pixel(min.x as u32, min.y as u32),
        Some([40, 0, 0, 255])
    );
}

/// The blob of `SpritesExample`: three animations on rows of the sheet, a seed so that the
/// run is repeatable.
#[test]
fn the_sprites_example_blob_runs_the_same_every_time() {
    let run = |seed| {
        let mut m = GridAnimationManager::with_seed(Vec2::splat(16.0), seed);
        for (name, row, frames, time) in [
            ("idle", 0.0, 4, 0.18),
            ("hop", 1.0, 6, 0.1),
            ("blink", 2.0, 8, 0.12),
        ] {
            m.add_animation(name, Vec2::new(0.0, row), frames, time, None, 0);
        }
        let mut trace = Vec::new();
        for _ in 0..120 {
            m.update(1.0 / 60.0);
            trace.push(m.iter().map(|(_, a)| a.index).collect::<Vec<_>>());
        }
        trace
    };
    assert_eq!(run(2024), run(2024));
    assert_ne!(run(2024), run(2025));
}

#[cfg(feature = "content")]
mod content {
    use super::*;
    use horizon_content::MemorySource;

    fn package() -> MemorySource {
        MemorySource::from_entries([
            (
                "Assets/sprites/blob/definition.hor",
                DEFINITION.as_bytes().to_vec(),
            ),
            ("Assets/sprites/blob/blob.png", picture()),
        ])
        .unwrap()
    }

    #[test]
    fn a_content_source_gives_the_same_sheet_as_a_resolver() {
        let (sheet, manager) = GridSpriteSheet::load_directory_from_source(
            &package(),
            "Assets/sprites/blob",
            "definition.hor",
            Some(1),
        )
        .unwrap();
        let (plain_sheet, plain_manager) = load(1);
        assert_eq!(sheet, plain_sheet);
        assert_eq!(manager.len(), plain_manager.len());
        let fuzz = |m: &GridAnimationManager| m.iter().map(|(_, a)| a.fuzz).collect::<Vec<_>>();
        assert_eq!(fuzz(&manager), fuzz(&plain_manager));
    }

    #[test]
    fn a_directory_the_source_does_not_have_is_an_error() {
        let result = GridSpriteSheet::load_directory_from_source(
            &package(),
            "Assets/sprites/nobody",
            "definition.hor",
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn a_definition_missing_a_field_is_an_error_naming_the_file_in_the_package() {
        let package = MemorySource::from_entries([
            (
                "Assets/sprites/blob/definition.hor",
                with(SIZE, SIZE, "").into_bytes(),
            ),
            ("Assets/sprites/blob/a.png", picture()),
        ])
        .unwrap();
        let error = GridSpriteSheet::load_directory_from_source(
            &package,
            "Assets/sprites/blob",
            "definition.hor",
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("Assets/sprites/blob/definition.hor: sprite.animations is missing"),
            "{error}"
        );
    }
}
