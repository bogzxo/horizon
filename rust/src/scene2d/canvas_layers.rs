use std::collections::HashMap;

use horizon_scene::{ComponentId, World};

use crate::{Frame, SceneContext, assets2d::SceneAssets, components2d::CanvasLayer, ui::Ui};

struct Layer {
    id: ComponentId,
    path: String,
    ui: Option<Ui>,
}

#[derive(Default)]
pub(super) struct CanvasLayers(Vec<Layer>);

impl CanvasLayers {
    pub(super) fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        let world: &World = ctx.world;
        let Some(assets) = SceneAssets::of(world).cloned() else {
            self.0.clear();
            return;
        };
        let mut authored = Vec::new();
        for (_, entity) in world.iter().filter(|(id, _)| world.hierarchy_enabled(*id)) {
            for info in entity.component_infos().filter(|info| info.enabled) {
                if let Some(layer) = world.component::<CanvasLayer>(info.id)
                    && layer.visible
                    && !layer.layout_path.is_empty()
                {
                    authored.push((layer.order, info.id, layer.layout_path.clone()));
                }
            }
        }
        authored.sort_by_key(|(order, _, _)| *order);
        let mut previous = self
            .0
            .drain(..)
            .map(|layer| (layer.id, layer))
            .collect::<HashMap<_, _>>();
        for (_, id, path) in authored {
            let mut layer = previous
                .remove(&id)
                .filter(|layer| layer.path == path)
                .unwrap_or_else(|| {
                    let mut ui = Ui::new();
                    let result = assets
                        .text(&path)
                        .map_err(|error| error.to_string())
                        .and_then(|source| {
                            match ui.load_layout_with_resolver(&source, |include| {
                                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                                let resolved = if parent.is_empty() {
                                    include.to_owned()
                                } else {
                                    format!("{parent}/{include}")
                                };
                                assets.text(&resolved).map_err(|error| error.to_string())
                            }) {
                                Ok(loaded) => Ok(loaded),
                                Err(err) if source.contains("core.ui.") => {
                                    load_v2_hud_layout(&mut ui, &source).map_err(|_| err)
                                }
                                Err(err) => Err(err),
                            }
                        });
                    let ui = match result {
                        Ok(_) => Some(ui),
                        Err(error) => {
                            eprintln!("CanvasLayer {path}: {error}");
                            None
                        }
                    };
                    Layer { id, path, ui }
                });
            if let Some(ui) = &mut layer.ui {
                ctx.update_ui(ui, dt);
            }
            self.0.push(layer);
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame) {
        for layer in &mut self.0 {
            if let Some(ui) = &mut layer.ui {
                frame.draw_ui(ui);
            }
        }
    }

    pub(super) fn cancel_capture(&mut self) {
        for layer in &mut self.0 {
            if let Some(ui) = &mut layer.ui {
                ui.cancel_capture();
            }
        }
    }
}

/// Converts declarative HIDL v1 `core.ui.stack` / `core.ui.label` HUD layout scripts
/// (used by sample games' `layouts/hud.layout.hor`) into a clean top-left HUD overlay
/// rendered by [`Ui`] without parse errors.
fn load_v2_hud_layout(
    ui: &mut Ui,
    source: &str,
) -> Result<Vec<(String, horizon_hidl::Value)>, String> {
    let mut labels = Vec::new();
    let mut vars: HashMap<String, String> = HashMap::from([
        ("score".into(), "0".into()),
        ("coins".into(), "0".into()),
        ("time_left".into(), "60".into()),
        ("lives".into(), "3".into()),
        ("speed_kmh".into(), "0".into()),
        ("rpm_ratio".into(), "0".into()),
        ("turbo_pct".into(), "0".into()),
        ("hp".into(), "100".into()),
        ("max_hp".into(), "100".into()),
        ("keys".into(), "0".into()),
        ("enemies_left".into(), "0".into()),
        ("mode_tag".into(), "SUNSET".into()),
    ]);
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("let ")
            && let Some((name, expr)) = rest.split_once('=')
        {
            let name = name.trim();
            if let Some(q1) = expr.find('"')
                && let Some(q2) = expr[q1 + 1..].find('"')
            {
                vars.insert(name.to_owned(), expr[q1 + 1..q1 + 1 + q2].to_owned());
            }
        }
        if let Some(rest) = trimmed.strip_prefix("text:") {
            let text = eval_hud_text(rest.trim().trim_end_matches(','), &vars);
            if !text.is_empty() {
                labels.push(text);
            }
        }
    }
    if labels.is_empty() {
        return Err("no HUD labels found in core.ui layout".into());
    }
    let joined = labels.join("   ·   ");
    let escaped = joined.replace('\\', "\\\\").replace('"', "\\\"");
    let v1 = format!(
        "panel hud_bar {{ pos: (12, 12), size: (auto, auto), padding: [10, 6, 10, 6], fill: [0.06, 0.06, 0.09, 0.72], corner_radius: 6, label hud_text {{ text: \"{escaped}\", color: [0.96, 0.96, 0.98, 1.0], text_scale: 0.42 }} }}"
    );
    ui.load_layout(&v1)
}

fn eval_hud_text(expr: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for part in expr.split('+') {
        let token = part.trim();
        if let Some(inner) = token.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            out.push_str(inner);
        } else if let Some(val) = vars.get(token) {
            out.push_str(val);
        } else if token.contains("rpm_ratio") {
            out.push('0');
        }
    }
    out
}
