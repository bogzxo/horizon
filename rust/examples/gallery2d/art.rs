//! The skins the gallery shows and the fonts they name, built in. No directory traversal at runtime.
pub struct Art;

/// The flat skin the engine ships, and after it the small skins with art that only the tests and the gallery use.
pub(crate) const PACKS: [&str; 4] = ["flat", "blocks", "glass", "patches"];

/// Where the skin of that name is among the files below.
pub(crate) fn skin_path(name: &str) -> String {
    match name {
        "flat" => "Assets/uix/flat/skin.hor".to_owned(),
        _ => format!("Assets/examples/skins/{name}/skin.hor"),
    }
}

// Use the same manifest for direct reads and directory-based theme discovery.
macro_rules! assets {
    ($($project:literal: [$($name:literal,)*],)*) => {
        const FILES: &[(&str,&[u8])] = &[
            $($((concat!("Assets/",$name), include_bytes!(concat!("../../../",$project,"/Assets/",$name))),)*)*
        ];
    };
}
assets!(
    "Horizon": [
        "fonts/cascadia_mono/cascadia_mono.ttf",
        "fonts/inter/inter.ttf",
        "uix/diagnostics/performance_card.layout.hor",
        "uix/diagnostics/performance_pass.layout.hor",
        "uix/diagnostics/performance_pill.layout.hor",
        "uix/flat/skin.hor",
        "uix/flat/themes/dark.hor",
        "uix/flat/themes/graphite.hor",
        "uix/flat/themes/horizon.hor",
        "uix/flat/themes/light.hor",
        "uix/flat/themes/midnight.hor",
        "uix/flat/themes/slate.hor",
        "uix/flat/themes/sunset.hor",
        "uix/flat/themes/visual_studio.hor",
    ],
    "Horizon.Testing": [
        "examples/fonts/blocks/blocks.fnt",
        "examples/fonts/blocks/blocks.png",
        "examples/skins/blocks/buttons.aseprite",
        "examples/skins/blocks/form.aseprite",
        "examples/skins/blocks/icons.aseprite",
        "examples/skins/blocks/panels.aseprite",
        "examples/skins/blocks/skin.hor",
        "examples/skins/blocks/sprites.hor",
        "examples/skins/glass/art.aseprite",
        "examples/skins/glass/skin.hor",
        "examples/skins/glass/sprites.hor",
        "examples/skins/patches/art.aseprite",
        "examples/skins/patches/skin.hor",
        "examples/skins/patches/sprites.hor",
    ],
);
impl horizon::ui::skin::AssetResolver for Art {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let path = path.replace('\\', "/");
        FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| bytes.to_vec())
    }
    fn list(&self, directory: &str, extension: &str) -> Vec<String> {
        let directory = directory.replace('\\', "/");
        let prefix = directory.trim_end_matches('/');
        FILES
            .iter()
            .filter_map(|(name, _)| {
                let (parent, file) = name.rsplit_once('/')?;
                (parent == prefix && file.ends_with(extension)).then(|| file.to_owned())
            })
            .collect()
    }
}

pub fn entries(
    pack: &horizon::ui::skin::SkinPack,
    renderer: &horizon::ui::skin::SkinRenderer,
) -> Result<Vec<horizon::ui::lists::Card>, String> {
    use horizon::{
        atlas::SpriteSheetDefinition,
        ui::{
            lists::Card,
            skin::{AssetResolver, SkinState},
        },
    };
    let mut names = std::collections::BTreeSet::new();
    if let Some(sheet) = pack.sheet.as_deref() {
        let atlas = SpriteSheetDefinition::open_with_bytes(sheet, |path| {
            Art.read(path)
                .ok_or_else(|| format!("missing sheet {path}"))
        })
        .map_err(|e| e.to_string())?;
        names.extend(atlas.sprites.into_keys());
    }
    names.extend(pack.sprites.iter().map(|s| s.name.clone()));
    names.extend(pack.regions.keys().cloned());
    Ok(names
        .into_iter()
        .filter_map(|name| {
            let sprite = renderer.resolve(&name, SkinState::Normal)?;
            let size = format!("{} \u{d7} {}", sprite.source.width, sprite.source.height);
            Some(Card::new(name).that_says(size).with_image(sprite.image.clone()).with_source(sprite.source))
        })
        .collect())
}
