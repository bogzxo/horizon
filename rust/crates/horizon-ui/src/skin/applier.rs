use std::sync::Arc;

use super::{AssetResolver, SkinLoadError, SkinPack, SkinRenderer, SkinnedSurface};
use crate::compositor::UiModule;
use crate::theme::Theme;
use crate::{Ui, Widget};

/// A skin that is ready to put on a screen: the pack a skin script made in its theme, the sprites cut out of its
/// art and the theme its colours make. Cloning shares the sprites.
///
/// ```ignore
/// let skin = Skin::load("Assets/uix/kenney/skin.hor", &FsResolver::new(root))?;
/// skin.apply(&mut ui);                                   // the colours, and the sprites for `Ui::paint_skin`
/// let ok = ui.add(skin.surface("button", Button::new("OK")));   // one widget in the skin's clothes
/// ```
#[derive(Debug, Clone)]
pub struct Skin {
    pack: Arc<SkinPack>,
    renderer: Arc<SkinRenderer>,
    theme: Theme,
}

impl Skin {
    /// Runs the skin script at `path` (and the skins it inherits), in the theme it names, and reads its art.
    pub fn load(path: &str, resolver: &impl AssetResolver) -> Result<Self, SkinLoadError> {
        Self::load_themed(path, resolver, None)
    }

    /// Like [`load`](Self::load) in the theme `theme` of the art (`green`, `grey`), the skin's own when `None`.
    pub fn load_themed(
        path: &str,
        resolver: &impl AssetResolver,
        theme: Option<&str>,
    ) -> Result<Self, SkinLoadError> {
        Self::from_pack(SkinPack::load_themed(path, resolver, theme)?, resolver)
    }

    /// A skin out of a pack that is already made, reading the art it names through `resolver`.
    pub fn from_pack(pack: SkinPack, resolver: &impl AssetResolver) -> Result<Self, SkinLoadError> {
        let renderer = SkinRenderer::from_skin(&pack, resolver)?;
        let theme = pack.resolve_theme();
        Ok(Self {
            pack: Arc::new(pack),
            renderer: Arc::new(renderer),
            theme,
        })
    }

    pub fn pack(&self) -> &SkinPack {
        &self.pack
    }

    /// What draws the sprites, shared by every widget made with [`surface`](Self::surface).
    pub fn renderer(&self) -> &Arc<SkinRenderer> {
        &self.renderer
    }

    /// The theme the colours of the skin make.
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// Dresses the whole of a UI in the skin: its colours become the theme and its sprites are what
    /// [`Ui::paint_skin`] draws. Call it again with another skin (or another theme of this one) to change the look
    /// of everything at once.
    pub fn apply(&self, ui: &mut Ui) {
        ui.set_skin(Some((*self.pack).clone()));
        ui.set_skin_renderer(Some((*self.renderer).clone()));
    }

    /// Dresses the UI of a module, see [`apply`](Self::apply).
    pub fn apply_to_module(&self, module: &mut UiModule) {
        self.apply(&mut module.ui);
    }

    /// Takes any skin off a UI, which goes back to its own theme.
    pub fn remove(ui: &mut Ui) {
        ui.set_skin(None);
    }

    /// A widget in the skin's clothes, drawn with the sprite of the skin called `region` (`button`, `panel`, `textbox`)
    /// in the state the widget is in. `ui.get::<SkinnedSurface<Button>>(id)` is how the widget is reached after.
    pub fn surface<W: Widget>(&self, region: &str, widget: W) -> SkinnedSurface<W> {
        SkinnedSurface::new(region, widget).with_skin(Arc::clone(&self.renderer))
    }
}
