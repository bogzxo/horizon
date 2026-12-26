//! Every skin under `Horizon/Assets/uix`, read off the disk the way the engine reads it and without a window (C#
//! `UISkinPackTests`): whether its files say what they have to, whether its sheet has (or falls back on) every piece of
//! art the components ask for in every theme, and whether every sprite it names lies inside of the picture it is cut out
//! of. A skin somebody adds is tested the day its folder is there. What `sonnet_scripted_properties.rs` and the sheet
//! tests of `horizon-atlas` already say is not said again here: a theme refused for naming a field of the skin, a theme
//! based on itself, a sheet that inherits from itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use horizon_atlas::{AsepriteFile, SpriteSheetDefinition};
use horizon_core::Color;
use horizon_ui::skin::{AssetResolver, FsResolver, Palette, SkinPack};
use horizon_ui::theme::Theme;

/// What the components and the layouts ask a skin with art for by name.
const WANTED: &[&str] = &[
    "button",
    "button_hover",
    "button_pressed",
    "button_selected",
    "button_flat",
    "button_flat_hover",
    "button_outline",
    "panel",
    "panel_window",
    "frame",
    "header",
    "slot",
    "check_on",
    "check_off",
    "radio_on",
    "radio_off",
    "slider_track",
    "slider_knob",
    "bar_frame",
    "bar_fill",
    "key",
    "selector",
    "arrow_up",
    "arrow_down",
    "arrow_left",
    "arrow_right",
    "heart",
    "star_flat",
    "round_check",
    "round_cross",
    "xbox_a",
    "xbox_dpad",
    "ps_cross",
    "key_w",
    "key_space",
    "mouse_left",
    "icon_lock",
    "icon_sword",
    "icon_shield",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Horizon/Assets/uix")
}

fn folder(skin: &str) -> PathBuf {
    root().join(skin)
}

/// Every folder that is a skin, by its name.
fn names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root())
        .expect("the skins are in the repository")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("skin.hor").is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn load(skin: &str, theme: Option<&str>) -> SkinPack {
    // The folder of all the skins is the resolver's root: a skin inherits from the one next to it.
    SkinPack::load_themed(&format!("{skin}/skin.hor"), &FsResolver::new(root()), theme)
        .unwrap_or_else(|error| panic!("{skin} {theme:?}: {error:?}"))
}

fn sheet(skin: &str) -> Option<SpriteSheetDefinition> {
    let file = folder(skin).join("sprites.hor");
    file.is_file().then(|| {
        SpriteSheetDefinition::load(&file)
            .unwrap_or_else(|error| panic!("{skin}'s sprites.hor: {error:?}"))
    })
}

/// The theme of the art a theme of the skin is drawn with: the one it names with `art`, or its own name.
fn art_of(pack: &SkinPack, theme: &str) -> String {
    pack.themes
        .get(theme)
        .and_then(|value| value.as_object())
        .and_then(|entries| entries.iter().find(|(key, _)| key == "art"))
        .and_then(|(_, value)| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| theme.to_owned())
}

fn close(a: Color, b: Color) -> bool {
    (a.r - b.r).abs() < 1e-3
        && (a.g - b.g).abs() < 1e-3
        && (a.b - b.b).abs() < 1e-3
        && (a.a - b.a).abs() < 1e-3
}

/// A skin, a theme file and nothing else, for the cases the skins of the repository don't make.
struct Files(BTreeMap<&'static str, &'static str>);

impl AssetResolver for Files {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.get(path).map(|text| text.as_bytes().to_vec())
    }

    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let prefix = format!("{directory}/");
        self.0
            .keys()
            .filter_map(|path| path.strip_prefix(prefix.as_str()))
            .filter(|name| !name.contains('/') && name.ends_with(extension))
            .map(str::to_owned)
            .collect()
    }
}

fn files(entries: &[(&'static str, &'static str)]) -> Files {
    Files(entries.iter().copied().collect())
}

#[test]
fn there_are_the_skins_that_were_asked_for() {
    let skins = names();
    for wanted in [
        "dead_revolver",
        "flat",
        "retro_windows",
        "kenney",
        "adventure",
        "dragon",
        "scifi",
    ] {
        assert!(skins.iter().any(|skin| skin == wanted), "{wanted}");
    }
}

#[test]
fn a_skin_says_what_it_is_called_and_which_theme_is_its_usual_one() {
    for skin in names() {
        let pack = load(&skin, None);
        assert!(
            pack.name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty()),
            "{skin} has no title, an options screen would have to call it by its folder"
        );
        // The one it comes up in is one of its themes.
        if pack.theme_names().next().is_some() {
            let usual = pack.theme_name.as_deref().unwrap_or_default();
            assert!(
                pack.theme_names().any(|name| name == usual),
                "{skin} comes up in '{usual}', which is none of its themes"
            );
        }
    }
}

#[test]
fn a_skin_has_its_credits_next_to_it() {
    for skin in names() {
        // The two the engine always had are its own. Whatever was got from somebody says who and under what.
        if matches!(skin.as_str(), "dead_revolver" | "flat") {
            continue;
        }
        let credits = folder(&skin).join("README.txt");
        assert!(
            credits.is_file(),
            "{skin} has art somebody made and no README.txt saying who"
        );
        let text = std::fs::read_to_string(credits).unwrap();
        assert!(text.contains("http"), "{skin}'s README.txt names no source");
    }
}

#[test]
fn the_themes_of_a_skin_are_the_themes_of_its_art() {
    for skin in names() {
        let Some(sheet) = sheet(&skin) else {
            continue;
        };
        let pack = load(&skin, None);
        // A theme the skin offers whose art the sheet hasn't got fails to load the day somebody picks it.
        for theme in pack.theme_names() {
            let art = art_of(&pack, theme);
            assert!(
                sheet.themes.contains_key(&art),
                "{skin}'s theme '{theme}' is drawn in '{art}', which its sheet has no art in"
            );
        }
    }
}

#[test]
fn the_flat_skin_has_its_themes_in_files_the_usual_one_first() {
    let pack = load("flat", None);
    assert_eq!(pack.theme_name.as_deref(), Some("horizon"));
    assert_eq!(
        pack.theme_names_usual_first(),
        [
            "horizon",
            "dark",
            "graphite",
            "light",
            "midnight",
            "slate",
            "sunset",
            "visual_studio"
        ]
    );
    // Every one has a file in the folder, and all of them can be put on.
    for theme in pack.theme_names() {
        assert!(
            folder("flat")
                .join("themes")
                .join(format!("{theme}.hor"))
                .is_file(),
            "{theme}"
        );
        let themed = load("flat", Some(theme));
        let _ = themed.apply_to_theme(&Theme::dark());
    }
}

#[test]
fn visual_studios_theme_has_its_own_terminal_colours_and_the_rest_work_theirs_out() {
    let studio = load("flat", Some("visual_studio"));
    assert_eq!(studio.metrics.terminal.len(), 16);
    // Nobody else wrote any, theirs are worked out of the rest of their colours like they always were.
    assert!(load("flat", Some("horizon")).metrics.terminal.is_empty());

    // A name that isn't one of the sixteen is refused.
    let refused = SkinPack::load(
        "skin.hor",
        &files(&[(
            "skin.hor",
            r#"let skin = { title: "T", terminal: { purple: vec(1, 1, 1, 1) } };"#,
        )]),
    );
    assert!(refused.is_err());
}

#[test]
fn a_theme_may_say_how_round_it_is_and_how_tall_a_row_is() {
    let files = files(&[
        ("skin.hor", r#"let skin = { title: "T", theme: "square" };"#),
        (
            "themes/square.hor",
            "let theme = { corner_radius: 0, popup_radius: 0, row_height: 22 };",
        ),
    ]);
    let pack = SkinPack::load("skin.hor", &files).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(pack.metrics.corner_radius, Some(0.0));
    assert_eq!(pack.metrics.popup_radius, Some(0.0));
    assert_eq!(pack.metrics.row_height, Some(22.0));
}

#[test]
fn themes_come_from_the_file_and_the_folder_and_a_base_is_known() {
    let skin = r#"let skin = { title: "T", theme: "dark", text_color: vec(0.9, 0.9, 0.9, 1.0), themes: { zinc: {}, dark: {} } };"#;
    let paper = r#"let theme = { title: "Paper", base: "dark", art: "zinc", background: vec(1.0, 1.0, 1.0, 1.0), text_color: vec(0.1, 0.1, 0.1, 1.0) };"#;
    let pack = SkinPack::load(
        "skin.hor",
        &files(&[("skin.hor", skin), ("themes/paper.hor", paper)]),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let mut names: Vec<&str> = pack.theme_names().collect();
    names.sort_unstable();
    assert_eq!(names, ["dark", "paper", "zinc"]);
    assert_eq!(pack.theme_names_usual_first()[0], "dark");
    assert_eq!(art_of(&pack, "paper"), "zinc");
    assert_eq!(art_of(&pack, "zinc"), "zinc");

    // A theme in both places is said, and so is a base that is not there.
    let both = SkinPack::load(
        "skin.hor",
        &files(&[
            ("skin.hor", skin),
            ("themes/dark.hor", r#"let theme = { title: "Dark" };"#),
        ]),
    )
    .unwrap_err();
    assert!(both.message.contains("both"), "{}", both.message);
    let lost = SkinPack::load_themed(
        "skin.hor",
        &files(&[
            ("skin.hor", skin),
            ("themes/lost.hor", r#"let theme = { base: "nowhere" };"#),
        ]),
        Some("lost"),
    )
    .unwrap_err();
    assert!(lost.message.contains("hasn't got"), "{}", lost.message);
}

#[test]
fn a_palette_of_four_colours_comes_out_whole_and_what_was_written_is_kept() {
    let colours: BTreeMap<String, Color> = [
        ("background", Color::rgba(1.0, 1.0, 1.0, 1.0)),
        ("surface", Color::rgba(0.9, 0.9, 0.9, 1.0)),
        ("text_color", Color::rgba(0.1, 0.1, 0.1, 1.0)),
        ("accent_color", Color::rgba(0.0, 0.0, 1.0, 1.0)),
        ("track_color", Color::rgba(0.5, 0.5, 0.5, 1.0)),
    ]
    .into_iter()
    .map(|(key, colour)| (key.to_owned(), colour))
    .collect();
    let palette = Palette::from_colors(&Theme::dark(), &colours);
    assert!(close(palette.field, Color::rgba(1.0, 1.0, 1.0, 1.0)));
    assert!(close(palette.track, Color::rgba(0.5, 0.5, 0.5, 1.0)));
    assert!(close(palette.panel, Color::rgba(0.9, 0.9, 0.9, 1.0)));
    assert!(
        palette.control.r < 0.9 && palette.control.r > 0.7,
        "the control steps off the surface towards the text"
    );
    assert!(close(palette.control_text, palette.text));
    assert!(close(palette.icon_label, palette.text));
    assert!((palette.border.a - 0.12).abs() < 1e-3);
    assert!((palette.hover.a - 0.08).abs() < 1e-3);
    assert!(close(palette.highlight, palette.accent.with_alpha(0.9)));
    assert!(!palette.is_dark());
}

#[test]
fn a_skin_with_art_has_everything_the_components_ask_for_in_every_theme() {
    for skin in names() {
        let Some(sheet) = sheet(&skin) else {
            continue;
        };
        let pack = load(&skin, None);
        let arts: Vec<Option<String>> = if pack.theme_names().next().is_some() {
            pack.theme_names()
                .map(|theme| Some(art_of(&pack, theme)))
                .collect()
        } else {
            vec![None]
        };
        for art in arts {
            for name in WANTED {
                let sprite = sheet.resolve(name, art.as_deref()).unwrap_or_else(|| {
                    panic!(
                        "{skin} has no '{name}' in {}, its own or borrowed",
                        art.as_deref().unwrap_or("its only look")
                    )
                });
                assert!(
                    image_of(&skin, &sprite.image_path).is_file(),
                    "{skin}'s '{name}' is cut out of '{}', which isn't there",
                    sprite.image_path
                );
                assert!(
                    sprite.width > 0 && sprite.height > 0,
                    "{skin}'s '{name}' is no size at all"
                );
            }
        }
    }
}

/// Where the picture a sprite is cut out of is: next to the sheet unless the sheet says where, and a pack that
/// inherits from another gives the paths of that one.
fn image_of(skin: &str, image: &str) -> PathBuf {
    let own = folder(skin).join(image);
    if own.is_file() {
        return own;
    }
    let direct = PathBuf::from(image);
    if direct.is_file() {
        return direct;
    }
    root().join(image)
}

/// How big a picture is, for the two kinds the skins are cut out of.
fn picture_size(path: &Path) -> (u32, u32) {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "png" {
        let bytes = std::fs::read(path).unwrap();
        let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        return (word(16), word(20));
    }
    AsepriteFile::open(path)
        .unwrap_or_else(|error| panic!("{}: {error:?}", path.display()))
        .size()
}

#[test]
fn every_sprite_of_a_skin_lies_inside_of_its_picture_with_borders_that_fit() {
    for skin in names() {
        let Some(sheet) = sheet(&skin) else {
            continue;
        };
        let mut sizes: BTreeMap<PathBuf, (u32, u32)> = BTreeMap::new();
        for name in sheet.sprites.keys() {
            let sprite = sheet
                .resolve(name, None)
                .unwrap_or_else(|| panic!("{skin}'s '{name}' does not resolve"));
            let path = image_of(&skin, &sprite.image_path);
            let (width, height) = *sizes
                .entry(path.clone())
                .or_insert_with(|| picture_size(&path));
            for frame in 0..sprite.frame_count().max(1) {
                let (x, y) = sprite.frame_at(frame);
                assert!(
                    x >= 0
                        && y >= 0
                        && x + sprite.width <= width as i32
                        && y + sprite.height <= height as i32,
                    "{skin}'s '{name}' frame {frame} is at {x}, {y} and {} by {}, outside of a picture of {width} by {height}",
                    sprite.width,
                    sprite.height
                );
            }
            // What keeps its size along the edges can't be more than there is of the sprite.
            let [left, top, right, bottom] = sprite.border;
            assert!(
                left + right <= sprite.width as f32 && top + bottom <= sprite.height as f32,
                "{skin}'s '{name}' has a border wider than itself"
            );
        }
    }
}

#[test]
fn a_pack_borrows_what_it_hasnt_got_at_the_size_that_art_was_drawn_for() {
    for skin in ["retro_windows", "kenney", "adventure", "dragon"] {
        let sheet = sheet(skin).unwrap();
        // Its own button is its own picture, drawn at whatever the skin draws its art at.
        let own = sheet.resolve("button", None).expect("a button");
        assert!(own.image_path.contains(skin), "{skin}: {}", own.image_path);
        assert_eq!(own.scale, 0.0, "{skin}");
        // A gamepad button it never had is Dead Revolver's, at the three times its size that was made for.
        let borrowed = sheet.resolve("xbox_a", None).expect("a gamepad button");
        assert!(
            borrowed.image_path.contains("dead_revolver"),
            "{skin}: {}",
            borrowed.image_path
        );
        assert_eq!(borrowed.scale, 3.0, "{skin}");
        // And only the sprites are borrowed, the themes of that pack are not this one's.
        assert!(!sheet.themes.contains_key("purple"), "{skin}");
    }
}

#[test]
fn the_high_resolution_pack_brings_icons_of_its_own() {
    let sheet = sheet("scifi").unwrap();
    // Pixel art blown up next to art this smooth looked like trash, so none of what a text draws is borrowed.
    for name in [
        "xbox_a",
        "xbox_dpad",
        "ps_cross",
        "key_w",
        "key_space",
        "mouse_left",
        "heart",
        "star_flat",
        "icon_lock",
        "icon_sword",
        "icon_shield",
        "arrow_up",
        "round_check",
    ] {
        let sprite = sheet
            .resolve(name, None)
            .unwrap_or_else(|| panic!("{name}"));
        assert!(
            sprite.image_path.contains("scifi"),
            "{name}: {}",
            sprite.image_path
        );
        assert_eq!(sprite.scale, 0.0, "{name}");
    }
    let skin = std::fs::read_to_string(folder("scifi").join("skin.hor")).unwrap();
    assert!(skin.contains("smooth: true"));
}

#[test]
fn a_sprite_says_what_to_write_on_it_in_when_its_face_is_not_the_colour_of_the_rest() {
    let sheet = sheet("kenney").unwrap();
    // The solid buttons are written on in white, the white panel in whatever the skin writes in.
    let button = sheet.resolve("button", Some("blue")).expect("a button");
    assert_eq!(button.text_color.map(|colour| colour[3]), Some(1.0));
    assert_eq!(button.text_color.map(|colour| colour[0]), Some(1.0));
    // The same goes for its other looks, they are the same button.
    let hover = sheet.resolve("button_hover", Some("blue")).expect("hover");
    assert_eq!(button.text_color, hover.text_color);
    let panel = sheet.resolve("panel", Some("blue")).expect("a panel");
    assert!(panel.text_color.is_none_or(|colour| colour[3] == 0.0));
}

#[test]
fn a_theme_is_a_layer_and_a_sprite_is_in_the_same_place_on_every_one() {
    let sheet = sheet("kenney").unwrap();
    let blue = sheet.resolve("button", Some("blue")).expect("blue");
    let red = sheet.resolve("button", Some("red")).expect("red");
    assert_eq!(blue.layer.as_deref(), Some("blue"));
    assert_eq!(red.layer.as_deref(), Some("red"));
    assert_eq!(
        (blue.x, blue.y, blue.width, blue.height),
        (red.x, red.y, red.width, red.height)
    );
}

#[test]
fn the_sakura_theme_is_a_layer_of_every_themed_file_of_dead_revolver() {
    let folder = folder("dead_revolver");
    for file in [
        "buttons",
        "panels",
        "form_elements",
        "value_bars",
        "cursors",
    ] {
        let document = AsepriteFile::open(folder.join(format!("{file}.aseprite")))
            .unwrap_or_else(|error| panic!("{file}: {error:?}"));
        assert!(
            document
                .layers()
                .iter()
                .any(|layer| layer.child_level == 0 && layer.name == "sakura"),
            "{file} has no layer called sakura"
        );
    }
    // The same button in pink, and not the purple it was made out of.
    let sheet = sheet("dead_revolver").unwrap();
    let pink = sheet.resolve("button", Some("sakura")).expect("pink");
    let purple = sheet.resolve("button", Some("purple")).expect("purple");
    assert_eq!(pink.layer.as_deref(), Some("sakura"));
    assert_ne!(pink.layer, purple.layer);
    assert!(
        load("dead_revolver", None)
            .theme_names()
            .any(|name| name == "sakura")
    );
}

#[test]
fn the_overlay_and_the_editor_have_their_layouts() {
    // The performance overlay is put together out of these, a build that leaves them behind has no overlay.
    let diagnostics = folder("diagnostics");
    for layout in [
        "performance_card.layout.hor",
        "performance_pill.layout.hor",
        "performance_pass.layout.hor",
    ] {
        assert!(diagnostics.join(layout).is_file(), "{layout}");
    }
    // And they are not a skin, nobody should be offered "diagnostics" on an options screen.
    assert!(!diagnostics.join("skin.hor").exists());
    assert!(!names().iter().any(|skin| skin == "diagnostics"));
}
