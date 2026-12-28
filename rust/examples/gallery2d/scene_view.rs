//! A viewport in 3D as a control of a `Ui` (`scene-view`).
//!
//! The world belongs to the page and is lent to the control for each frame. The map in the corner is a second camera on the same
//! world.

use std::sync::{Arc, Mutex};

use horizon::assets3d::CookService;
use horizon::components3d::{BlockKind3D, Environment3D, PrototypeBlock3D, Quality3D};
use horizon::core::threading::WorkScheduler;
use horizon::graphics::OwnLayer;
use horizon::prelude::*;
use horizon::scene::{EntityId, Spatial, Transform3D, World};
use horizon::scene_view::{SceneView, SecondaryView, Steering, ViewCamera};
use horizon::scene3d::Meshes3D;
use horizon_ui::prelude::*;

use crate::{Control, GalleryScene};

/// The side of the map, and how far it is from the corner.
const MAP: f32 = 200.0;
const EDGE: f32 = 24.0;

pub struct SceneViewPage {
    ui: Ui,
    view: WidgetId,
    says: WidgetId,
    world: World,
    map: OwnLayer,
}

fn yard() -> World {
    let mut world = World::new();
    let sky = world.spawn("Sky");
    world.add(sky, Environment3D { time_of_day: Some(9.0), ..Environment3D::default() });
    let blocks = [
        ("The ground", BlockKind3D::Box, vec3(16.0, 0.2, 16.0), vec3(0.0, -0.1, 0.0), "slate"),
        ("An archway", BlockKind3D::Archway, vec3(3.0, 3.0, 0.6), vec3(0.0, 0.0, -4.0), "putty"),
        ("Stairs", BlockKind3D::LinearStairs, vec3(2.0, 1.6, 3.0), vec3(-4.0, 0.0, 0.0), "putty"),
        ("A pillar", BlockKind3D::Pillar, vec3(0.7, 3.0, 0.7), vec3(4.0, 0.0, -3.0), "blue"),
        ("A pillar", BlockKind3D::Pillar, vec3(0.7, 3.0, 0.7), vec3(4.0, 0.0, 2.0), "blue"),
        ("A ball", BlockKind3D::Sphere, Vec3::splat(1.4), vec3(1.0, 0.0, 1.0), "orange"),
    ];
    for (name, shape, size, at, material) in blocks {
        let id = world.spawn(name);
        world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
        world.add(id, PrototypeBlock3D { shape, size, material: material.into(), ..PrototypeBlock3D::default() });
    }
    world
}

impl SceneViewPage {
    pub fn new() -> Self {
        // Blocks are made and cooked while it runs. A finished game brings its cooked meshes and has `Meshes3D` already.
        let project = std::env::temp_dir().join("horizon-gallery");
        let meshes = Meshes3D::shared(Arc::new(Mutex::new(CookService::new(project, WorkScheduler::new(2)))));
        let mut ui = Ui::new();
        let view = ui.add(SceneView::new(&meshes).with_steering(Steering::EXPLORE).named("The yard"));
        let says = ui.add(Label::new("Click something"));
        ui.set_focus(Some(view));
        Self { ui, view, says, world: yard(), map: OwnLayer::new() }
    }

    fn mark(&mut self, found: Option<EntityId>) {
        let name = found.and_then(|id| Some(self.world.get(id)?.name().to_owned()));
        if let Some(label) = self.ui.get_mut::<Label>(self.says) {
            label.set_text(name.unwrap_or_else(|| "Nothing".into()));
        }
        if let Some(view) = self.ui.get_mut::<SceneView>(self.view) {
            view.extractor.mark(found);
        }
    }
}

impl GalleryScene for SceneViewPage {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let room = ctx.viewport;
        let place = |position, size| Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), position, size, ..Style::default() };
        self.ui.set_style(self.view, place(vec2(EDGE, 64.0), vec2(room.width - EDGE * 2.0, (room.height - 136.0).max(160.0))));
        self.ui.set_style(self.says, place(vec2(EDGE * 2.0, 80.0), vec2(320.0, 24.0)));
        self.ui.update(ctx.input, room, dt);
        self.ui.drain_actions().for_each(drop);
        let clicked = self.ui.get_mut::<SceneView>(self.view).and_then(SceneView::take_click);
        if let Some(found) = clicked {
            self.mark(found);
        }
        if self.wants_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
        let Some(view) = self.ui.get_mut::<SceneView>(self.view) else { return };
        let area = view.area();
        let map = SecondaryView {
            layer: self.map.get(),
            area: Rect::new(area.right() - MAP - EDGE, area.y + EDGE, MAP, MAP),
            camera: ViewCamera::towards(vec3(0.0, 22.0, 0.1), Vec3::ZERO).render_camera(),
            quality: Quality3D::Performance,
        };
        frame.ui_canvas.gpu_layer(map.layer, map.area);
        frame.ui_canvas.stroke_rect(map.area, 0.0, 1.0, Color::WHITE.with_alpha(0.5));
        view.draw(&self.world, area, &[map], None, frame);
    }

    fn controls(&self) -> Vec<Control> {
        [
            ("Left button or arrow keys", "turn it"),
            ("Right button, W, A, S, D", "look around and fly"),
            ("Wheel, + and -", "zoom"),
            ("1, 3, 7 and 5 of the keypad", "from the front, the side, the top, without perspective"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw() || self.ui.get::<SceneView>(self.view).is_some_and(SceneView::is_loading)
    }
}
