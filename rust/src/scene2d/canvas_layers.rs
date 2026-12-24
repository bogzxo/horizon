//! What the `CanvasLayer`s of a scene show over it.

use std::collections::HashMap;
use std::rc::Rc;

use horizon_scene::ComponentId;
use horizon_ui::layout_script::LayoutView;
use horizon_ui::skin::AssetResolver;

use crate::{Frame, SceneContext, assets2d::SceneAssets, layouts::SceneLayouts, ui::Ui};

struct Layer {
    id: ComponentId,
    path: String,
    ui: Ui,
    /// What is shown, and which tree of [`SceneLayouts`] it came from.
    view: Option<LayoutView>,
    revision: u64,
}

#[derive(Default)]
pub(super) struct CanvasLayers(Vec<Layer>);

impl CanvasLayers {
    /// `stands_still` says that the game under the layouts isn't played now, so that its keys are theirs.
    pub(super) fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32, stands_still: bool) {
        for problem in SceneLayouts::follow(ctx.world) {
            eprintln!("{problem}");
        }
        let mut known: HashMap<_, _> = self.0.drain(..).map(|layer| (layer.id, layer)).collect();
        let assets = SceneAssets::of(ctx.world).cloned();
        for now in ctx.world.resources.get::<SceneLayouts>().into_iter().flat_map(SceneLayouts::shown) {
            let same = known.remove(&now.layer).filter(|layer| layer.path == now.path);
            let mut layer = same.unwrap_or_else(|| Layer {
                id: now.layer,
                path: now.path.to_owned(),
                ui: Ui::new(),
                view: None,
                revision: 0,
            });
            if layer.revision != now.revision {
                layer.revision = now.revision;
                let shown = match &mut layer.view {
                    Some(view) => view.update(&mut layer.ui, now.tree.clone()),
                    None => {
                        let files = assets.clone().map(|assets| Rc::new(Files(assets)) as Rc<dyn AssetResolver>);
                        LayoutView::build(&mut layer.ui, now.tree.clone(), files).map(|view| layer.view = Some(view))
                    }
                };
                if let Err(error) = shown {
                    eprintln!("{}:{error}", now.path);
                }
            }
            self.0.push(layer);
        }
        for layer in &mut self.0 {
            layer.ui.set_over_a_game(!stands_still);
            ctx.update_ui(&mut layer.ui, dt);
            SceneLayouts::note_used(ctx.world, &layer.ui);
            let actions: Vec<_> = layer.ui.drain_actions().collect();
            let Some(view) = &layer.view else { continue };
            let said: Vec<_> =
                actions.iter().flat_map(|(widget, action)| view.said(&layer.ui, *widget, action)).collect();
            if !said.is_empty() {
                SceneLayouts::hear(ctx.world, said);
            }
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame) {
        for layer in &mut self.0 {
            frame.draw_ui(&mut layer.ui);
        }
    }

    pub(super) fn cancel_capture(&mut self) {
        for layer in &mut self.0 {
            layer.ui.cancel_capture();
        }
    }
}

/// The files of the project, for the images of a layout.
struct Files(SceneAssets);

impl AssetResolver for Files {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.assets().bytes(path).ok()
    }
}
