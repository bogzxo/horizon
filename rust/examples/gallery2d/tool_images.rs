//! One image to look at closely, and two versions of another (`tool-images`).
//!
//! At the left is a sky in the light of its sun, which no screen can show at once. The buttons over it change the exposure and the
//! tone map, mark what is too bright, or show the left part as an ordinary screen does. At the right are two versions of a small
//! image beside each other, over each other, or with the pixels that differ marked. Each control says which buttons there are, and
//! the page puts them into a toolbar.

use std::sync::Arc;

use horizon::graphics::{Filter, FloatImage};
use horizon::prelude::*;
use horizon_ui::controls::Toolbar;
use horizon_ui::image_tools::hdr::{HdrBuffer, HdrLook};
use horizon_ui::image_tools::{ImageInspector, ImagePair, ImagePairView, ImageTool, ImageVersion, PairMode};
use horizon_ui::prelude::*;

use crate::{Control, GalleryScene};

/// Red, green and blue light of a sky at `(x, y)`, each from 0 to 1.
fn sky(x: f32, y: f32) -> [f32; 3] {
    let away = vec2((x - 0.68) * 1.6, y - 0.52).length();
    let sun = if away < 0.035 { 40.0 } else { 0.9 / (1.0 + away * away * 90.0) };
    let is_ground = y > 0.66 + (x * 9.0).sin() * 0.02 + (x * 23.0).sin() * 0.008;
    if is_ground {
        let near = (y - 0.6) * 0.12;
        return [near + 0.02, near * 0.9 + 0.012, near * 0.5 + 0.02];
    }
    let glow = 0.75 * y * y;
    [glow + 0.06 + sun, glow * 0.5 + 0.09 + sun * 0.72, 0.42 - y * 0.24 + sun * 0.36]
}

fn hdr() -> Option<(HdrBuffer, Image)> {
    let (wide, high) = (720_u32, 450_u32);
    let light = (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))).flat_map(|(x, y)| {
        let [r, g, b] = sky(x as f32 / wide as f32, y as f32 / high as f32);
        [r, g, b, 1.0]
    });
    let light = HdrBuffer::of(&FloatImage::from_rgba(wide, high, light.collect::<Vec<_>>()).ok()?);
    let image = light.image(&HdrLook::default(), Filter::Linear).ok()?;
    Some((light, image))
}

/// A lamp of 16 by 16 pixels, `lit` or not. The one that is lit also stands on a larger foot.
fn lamp(lit: bool) -> Option<Image> {
    let color = |x: i32, y: i32| -> [u8; 4] {
        let from_middle = (x * 2 - 15).abs();
        match y {
            2..=7 if from_middle <= y * 2 - 3 && from_middle <= 9 => {
                if lit { [255, 214, 120, 255] } else { [96, 92, 110, 255] }
            }
            8..=12 if from_middle <= 1 => [74, 70, 88, 255],
            13..=14 if from_middle <= if lit { 7 } else { 5 } => [74, 70, 88, 255],
            _ => [0; 4],
        }
    };
    let pixels = (0..16).flat_map(|y| (0..16).flat_map(move |x| color(x, y)));
    Image::from_rgba(16, 16, pixels.collect::<Vec<_>>(), Filter::Nearest).ok()
}

pub struct ToolImages {
    ui: Ui,
    one: WidgetId,
    pair: WidgetId,
    bars: [WidgetId; 2],
}

impl ToolImages {
    pub fn new() -> Self {
        let mut one = ImageInspector::new();
        if let Some((light, image)) = hdr() {
            one.show_hdr(Arc::new(light), image, "HDR · 5.2 MB");
        }
        let version = |caption: &str, facts: &str, lit| ImageVersion {
            caption: caption.to_owned(),
            facts: facts.to_owned(),
            image: lamp(lit).map(Ok),
        };
        let mut pair = ImagePairView::new();
        pair.set_pair(ImagePair::new([
            version("Last Commit", "214 B", false),
            version("Current", "231 B", true),
        ]));
        pair.has_checks = true;

        let mut ui = Ui::new();
        let (one, pair) = (ui.add(one), ui.add(pair));
        let bars = [(); 2].map(|()| ui.add(Toolbar::default().floating()));
        ui.set_focus(Some(one));
        Self { ui, one, pair, bars }
    }
}

impl GalleryScene for ToolImages {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let edge = 24.0;
        let room = ctx.viewport;
        let size = vec2((room.width - edge * 3.0) * 0.5, (room.height - 64.0 - 72.0).max(160.0));
        for (at, id) in [self.one, self.pair].into_iter().enumerate() {
            let place = Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(edge + at as f32 * (size.x + edge), 64.0),
                size,
                ..Style::default()
            };
            self.ui.set_style(id, place);
            let tools = match at {
                0 => self.ui.get::<ImageInspector>(id).map(ImageInspector::tools),
                _ => self.ui.get::<ImagePairView>(id).map(ImagePairView::tools),
            };
            let most = size - vec2(edge, edge);
            let tools = tools.unwrap_or_default();
            if self.ui.get::<Toolbar>(self.bars[at]).is_some_and(|bar| bar.tools() != tools)
                && let Some(bar) = self.ui.get_mut::<Toolbar>(self.bars[at])
            {
                bar.set_tools(tools);
            }
            let bar = self.ui.get::<Toolbar>(self.bars[at]).map_or(Vec2::ZERO, |bar| bar.measure(&Font::ui(), most));
            let place = Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(edge + (at + 1) as f32 * size.x + at as f32 * edge - bar.x - 8.0, 64.0 + 8.0),
                size: bar,
                ..Style::default()
            };
            self.ui.set_style(self.bars[at], place);
        }
        if ctx.input.pressed(Key::F2)
            && let Some(view) = self.ui.get_mut::<ImagePairView>(self.pair)
        {
            view.set_mode(match view.mode() {
                PairMode::SideBySide => PairMode::Swipe,
                PairMode::Swipe => PairMode::Difference,
                PairMode::Difference => PairMode::SideBySide,
            });
        }
        self.ui.update(ctx.input, room, dt);
        let actions: Vec<_> = self.ui.drain_actions().collect();
        let bounds = Rect::from_min_size(Vec2::ZERO, size);
        for (from, action) in actions {
            let Some(tool) = ImageTool::of(&action) else { continue };
            if from == self.bars[0] && let Some(view) = self.ui.get_mut::<ImageInspector>(self.one) {
                view.press(tool, bounds);
            } else if from == self.bars[1] && let Some(view) = self.ui.get_mut::<ImagePairView>(self.pair) {
                view.press(tool, bounds);
            }
        }
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [
            ("[ and ]", "darker and brighter"),
            ("T, F, Z, S", "tone map, false color, zebras, split"),
            ("Wheel, 0 and 1", "zoom, all of it, real size"),
            ("F2", "how the two versions are shown"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
