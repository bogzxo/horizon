//! Only the reference pack closure is embedded. No directory traversal at runtime.
pub struct Art;
// Use the same manifest for direct reads and directory-based theme discovery.
macro_rules! assets {
    ($($name:literal,)*) => {
        const FILES: &[(&str,&[u8])] = &[
            $((concat!("Assets/",$name), include_bytes!(concat!("../../../Horizon/Assets/",$name))),)*
        ];
    };
}
assets!(
    "fonts/cascadia_mono/cascadia_mono.ttf",
    "fonts/inter/inter.ttf",
    "fonts/klaxon_mono/klaxon_mono.fnt",
    "fonts/klaxon_mono/klaxon_mono.png",
    "fonts/vcr_mono/vcr_mono.fnt",
    "fonts/vcr_mono/vcr_mono.png",
    "uix/adventure/art.aseprite",
    "uix/adventure/skin.hor",
    "uix/adventure/sprites.hor",
    "uix/dead_revolver/banners.aseprite",
    "uix/dead_revolver/base.hor",
    "uix/dead_revolver/buttons.aseprite",
    "uix/dead_revolver/ClickEffects_Cross.aseprite",
    "uix/dead_revolver/ClickEffects_Crosshair.aseprite",
    "uix/dead_revolver/ClickEffects_Ripple.aseprite",
    "uix/dead_revolver/ClickEffects_Square.aseprite",
    "uix/dead_revolver/ClickEffects_Star.aseprite",
    "uix/dead_revolver/cursors.aseprite",
    "uix/dead_revolver/decorators.aseprite",
    "uix/dead_revolver/form_elements.aseprite",
    "uix/dead_revolver/gdb-keyboard.aseprite",
    "uix/dead_revolver/gdb-playstation.aseprite",
    "uix/dead_revolver/gdb-xbox.aseprite",
    "uix/dead_revolver/grid.aseprite",
    "uix/dead_revolver/grid_animated.aseprite",
    "uix/dead_revolver/hearts.aseprite",
    "uix/dead_revolver/jewel.aseprite",
    "uix/dead_revolver/lists.aseprite",
    "uix/dead_revolver/panels.aseprite",
    "uix/dead_revolver/selectors.aseprite",
    "uix/dead_revolver/skill_tree.aseprite",
    "uix/dead_revolver/skin.hor",
    "uix/dead_revolver/skin_plain.hor",
    "uix/dead_revolver/sprites.hor",
    "uix/dead_revolver/stars.aseprite",
    "uix/dead_revolver/tooltips.aseprite",
    "uix/dead_revolver/value_bars.aseprite",
    "uix/dead_revolver/value_slots.aseprite",
    "uix/diagnostics/performance_card.layout.hor",
    "uix/diagnostics/performance_pass.layout.hor",
    "uix/diagnostics/performance_pill.layout.hor",
    "uix/dragon/art.aseprite",
    "uix/dragon/skin.hor",
    "uix/dragon/sprites.hor",
    "uix/flat/skin.hor",
    "uix/flat/themes/dark.hor",
    "uix/flat/themes/graphite.hor",
    "uix/flat/themes/horizon.hor",
    "uix/flat/themes/light.hor",
    "uix/flat/themes/midnight.hor",
    "uix/flat/themes/slate.hor",
    "uix/flat/themes/sunset.hor",
    "uix/flat/themes/visual_studio.hor",
    "uix/ink/art.aseprite",
    "uix/ink/skin.hor",
    "uix/ink/sprites.hor",
    "uix/kenney/art.aseprite",
    "uix/kenney/skin.hor",
    "uix/kenney/sprites.hor",
    "uix/retro_windows/art.aseprite",
    "uix/retro_windows/skin.hor",
    "uix/retro_windows/sprites.hor",
    "uix/scifi/art.aseprite",
    "uix/scifi/skin.hor",
    "uix/scifi/sprites.hor",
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
