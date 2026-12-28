//! Whether a window is dark or light, and its colors.
use horizon::ui::Ui;
use horizon::ui::platform::PlatformAppearance;
use horizon::ui::skin::{AssetResolver, SkinPack};
use horizon::ui::theme::Theme;

/// The skin that every application has.
struct Flat;

impl AssetResolver for Flat {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let text = match path {
            "skin.hor" => include_str!("../../../../Horizon/Assets/uix/flat/skin.hor"),
            "themes/dark.hor" => include_str!("../../../../Horizon/Assets/uix/flat/themes/dark.hor"),
            "themes/light.hor" => include_str!("../../../../Horizon/Assets/uix/flat/themes/light.hor"),
            _ => return None,
        };
        Some(text.into())
    }

    fn list(&self, directory: &str, _: &str) -> Vec<String> {
        match directory.trim_end_matches('/') {
            "themes" => vec!["dark.hor".into(), "light.hor".into()],
            _ => vec![],
        }
    }
}

/// What the layout says with `theme:` on its outermost part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wish {
    #[default]
    System,
    Dark,
    Light,
}

impl Wish {
    pub fn read(word: &str) -> Self {
        match word {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }
}

#[derive(Default)]
pub struct Look {
    pub wish: Wish,
    is_dark: Option<bool>,
}

impl Look {
    /// Gives the window its colors if it doesn't have those yet that it should have now.
    pub fn dress(&mut self, ui: &mut Ui) {
        PlatformAppearance::apply_to_ui(ui);
        let is_dark = match self.wish {
            Wish::System => ui.appearance().dark.unwrap_or(true),
            wish => wish == Wish::Dark,
        };
        if self.is_dark.replace(is_dark) == Some(is_dark) {
            return;
        }
        let (theme, name) = if is_dark { (Theme::dark(), "dark") } else { (Theme::light(), "light") };
        ui.set_theme(theme);
        match SkinPack::load_themed("skin.hor", &Flat, Some(name)) {
            Ok(skin) => ui.set_skin(Some(skin)),
            Err(why) => eprintln!("Can't load the window theme: {why}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_dark_or_light() {
        let (mut ui, mut look) = (Ui::new(), Look { wish: Wish::Dark, is_dark: None });
        look.dress(&mut ui);
        let dark = ui.theme.background;
        look.wish = Wish::Light;
        look.dress(&mut ui);
        let light = ui.theme.background;
        assert!(dark.r < 0.3 && light.r > 0.9, "{dark:?} {light:?}");
        assert!(ui.theme.text.r < 0.3);
    }
}
