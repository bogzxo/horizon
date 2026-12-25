//! The HUD: the layout script `dungeon_hud.layout.hor` run into a UI module of a compositor, and the four things on it the game
//! writes to, the health bar and three lines of text. A text is only written when it is another text, a label that
//! is told the same thing every frame makes a string of it every frame.

use horizon::assets2d::SceneAssets;
use horizon::ui::WidgetId;
use horizon::ui::compositor::{ModuleId, UiCompositor};
use horizon::ui::layout_script::UiLayout;
use horizon::ui::prelude::{Label, ProgressBar};

use super::assets;

pub struct Hud {
    pub compositor: UiCompositor,
    module: ModuleId,
    health: WidgetId,
    found: WidgetId,
    notice: WidgetId,
    banner: WidgetId,
    found_text: String,
    notice_text: String,
    banner_text: String,
    health_value: f32,
}

impl Hud {
    pub fn load(scope: &SceneAssets) -> Result<Self, String> {
        let source = scope
            .text(assets::HUD)
            .map_err(|error| format!("{}: {error}", assets::HUD))?;
        let mut compositor = UiCompositor::new();
        let module = compositor.create_named("hud");
        let target = compositor
            .module_mut(module)
            .ok_or_else(|| "the HUD module is gone".to_owned())?;
        let layout = UiLayout::load(&mut target.ui, &source, assets::HUD)?;
        layout.apply(target);
        let part = |name: &str| {
            layout
                .get(name)
                .ok_or_else(|| format!("{} has no `{name}`", assets::HUD))
        };
        Ok(Self {
            health: part("health")?,
            found: part("found")?,
            notice: part("notice")?,
            banner: part("banner")?,
            compositor,
            module,
            found_text: String::new(),
            notice_text: String::new(),
            banner_text: String::new(),
            health_value: 1.0,
        })
    }

    pub fn set_health(&mut self, fraction: f32) {
        if (fraction - self.health_value).abs() < f32::EPSILON {
            return;
        }
        self.health_value = fraction;
        if let Some(module) = self.compositor.module_mut(self.module) {
            if let Some(bar) = module.ui.get_mut::<ProgressBar>(self.health) {
                bar.value = fraction;
            }
            module.ui.invalidate();
        }
    }

    pub fn set_found(&mut self, text: &str) {
        if self.found_text != text {
            text.clone_into(&mut self.found_text);
            self.write(self.found, text);
        }
    }

    pub fn set_notice(&mut self, text: &str) {
        if self.notice_text != text {
            text.clone_into(&mut self.notice_text);
            self.write(self.notice, text);
        }
    }

    pub fn set_banner(&mut self, text: &str) {
        if self.banner_text != text {
            text.clone_into(&mut self.banner_text);
            self.write(self.banner, text);
        }
    }

    fn write(&mut self, label: WidgetId, text: &str) {
        if let Some(module) = self.compositor.module_mut(self.module) {
            if let Some(label) = module.ui.get_mut::<Label>(label) {
                label.set_text(text);
            }
            module.ui.invalidate();
        }
    }
}
