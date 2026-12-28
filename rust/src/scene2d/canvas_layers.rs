//! What the `CanvasLayer`s of a scene show over it.

use std::collections::HashMap;
use std::rc::Rc;

use horizon_scene::ComponentId;
use horizon_core::Rect;
use horizon_ui::layout_script::{Design, LayoutView};
use horizon_ui::skin::AssetResolver;

use crate::ui::{Keys, Ui};
use crate::{Frame, SceneContext, assets2d::SceneAssets, layouts::SceneLayouts};

struct Layer {
    id: ComponentId,
    path: String,
    ui: Ui,
    /// What is shown, and which tree of [`SceneLayouts`] it came from.
    view: Option<LayoutView>,
    revision: u64,
    menu: bool,
    /// The screen it is made for, if it says so.
    design: Option<Design>,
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
                menu: false,
                design: None,
            });
            layer.menu = now.menu;
            layer.design = now.tree.design;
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
        // The highest menu has the keys, and nothing else gets any while there is one.
        let menu = self.0.iter().rposition(|layer| layer.menu);
        let deaf = ctx.world.resources.get::<SceneLayouts>().is_some_and(SceneLayouts::is_deaf);
        for (at, layer) in self.0.iter_mut().enumerate() {
            layer.ui.set_keys(match menu {
                _ if deaf => Keys::None,
                Some(menu) if menu == at => Keys::Menu,
                Some(_) => Keys::None,
                None if stands_still => Keys::All,
                None => Keys::OverAGame,
            });
            ctx.update_ui_made_for(&mut layer.ui, layer.design, dt);
            SceneLayouts::note_used(ctx.world, &layer.ui);
            let actions: Vec<_> = layer.ui.drain_actions().collect();
            let Some(view) = layer.view.as_ref().filter(|_| !deaf) else { continue };
            let said: Vec<_> =
                actions.iter().flat_map(|(widget, action)| view.said(&layer.ui, *widget, action)).collect();
            if !said.is_empty() {
                SceneLayouts::hear(ctx.world, said);
            }
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame) {
        for layer in &mut self.0 {
            frame.draw_ui_made_for(&mut layer.ui, layer.design);
        }
    }

    /// Where the part is that has the name `says` or shows this text, in the highest layout that has one. `remove#2` is the
    /// second of those, for the lines of a list.
    pub(super) fn part(&self, viewport: Rect, says: &str) -> Option<Rect> {
        self.0.iter().rev().find_map(|layer| {
            let view = layer.view.as_ref()?;
            let bounds = layer.ui.bounds(view.find(says)?)?;
            let scale = layer.design.map_or(1.0, |design| design.on(viewport).0);
            Some(Rect::new(bounds.x * scale, bounds.y * scale, bounds.width * scale, bounds.height * scale))
        })
    }

    /// What can be clicked, each with its name and what it shows. None while no layout is there.
    pub(super) fn parts_to_click(&self) -> Option<Vec<String>> {
        let mut all: Vec<(String, usize)> = Vec::new();
        let mut views = self.0.iter().rev().filter_map(|layer| layer.view.as_ref()).peekable();
        views.peek()?;
        for part in views.flat_map(LayoutView::parts).filter(|part| part.properties.iter().any(|(name, _)| name.starts_with("on_"))) {
            let words = [part.name.clone(), part.shown().next().map(|text| format!("\"{text}\""))];
            let words = words.into_iter().flatten().collect::<Vec<_>>().join(" ");
            match all.iter_mut().find(|(other, _)| *other == words) {
                Some((_, count)) => *count += 1,
                None if words.is_empty() => {}
                None => all.push((words, 1)),
            }
        }
        Some(all.into_iter().map(|(words, count)| if count > 1 { format!("{words} ({count} of them)") } else { words }).collect())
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
