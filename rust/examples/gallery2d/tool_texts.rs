//! Two versions of a text beside each other, and two changed ones that become one (`tool-texts`).
//!
//! Above is a comparison. The change that the pointer or the caret is at has its buttons over it, and the right side is written in
//! like any other text. Below is a merge of a file that two people changed. Where each of them changed another value the values are
//! told apart, so only what both changed is asked for. Alt+1 to Alt+4 decide, F6 and Alt+F6 go to the other text.

use horizon::prelude::*;
use horizon_ui::compare::{
    ChangeButton, CompareLook, CompareModel, CompareSide, CompareView, ValueChange,
};
use horizon_ui::merge::{MergeTexts, MergeView};
use horizon_ui::prelude::*;

use crate::{Control, GalleryScene};

const COMMON: &str = "\
behaviour Yard for prefabs.yard {
    var speed: f32 = 7.5;
    var lamps: int = 2;

    on ready {
        gate.open(time: 2, depth: 3);
        weather.change(clouds: 0.7, wind: 0.5);
        me.sound.play(\"evening\");
    }

    on tick(dt) {
        me.body.move(this.speed * dt);
    }

    func close() {
        gate.close();
    }
}
";

/// What one side made of it.
fn changed(changes: &[(&str, &str)]) -> String {
    changes
        .iter()
        .fold(COMMON.to_owned(), |text, (old, new)| text.replace(old, new))
}

/// A change can be put back, and the values of the first lines are known by name.
struct Versions;

#[derive(Clone, Copy, PartialEq)]
struct PutBack;

impl CompareModel for Versions {
    type Does = PutBack;

    fn buttons(&self, is_editable: bool) -> Vec<(PutBack, ChangeButton)> {
        let button = ChangeButton {
            label: "Put Back",
            tip: "What was there before comes back",
        };
        if is_editable {
            vec![(PutBack, button)]
        } else {
            Vec::new()
        }
    }

    fn acts(view: &mut CompareView<Self>, _does: PutBack, change: usize) {
        view.put_back(change);
    }

    fn values(&self, before: &str, now: &str) -> Vec<ValueChange> {
        let value = |text: &str, name: &str| {
            let mut lines = text.lines();
            let line = lines.find_map(|line| line.trim().strip_prefix(name));
            let (_, value) = line?.split_once(" = ")?;
            Some(value.trim_end_matches(';').to_owned())
        };
        let change = |name: &str| {
            let sign = format!("var {name}: ");
            let (before, now) = (value(before, &sign)?, value(now, &sign)?);
            (before != now).then(|| ValueChange {
                of: "Yard".to_owned(),
                name: name.to_owned(),
                before,
                now,
                ..ValueChange::default()
            })
        };
        ["speed", "lamps"].into_iter().filter_map(change).collect()
    }
}

pub struct ToolTexts {
    ui: Ui,
    compare: WidgetId,
    merge: WidgetId,
}

impl ToolTexts {
    pub fn new() -> Self {
        let mine = changed(&[
            ("f32 = 7.5", "f32 = 9.0"),
            ("time: 2", "time: 4"),
            ("clouds: 0.7", "clouds: 0.9"),
            ("\"evening\"", "\"night\""),
        ]);
        let theirs = changed(&[
            ("int = 2", "int = 5"),
            ("depth: 3", "depth: 1"),
            ("clouds: 0.7", "clouds: 0.2"),
            (
                "        gate.close();\n",
                "        gate.close();\n        lamps.dim();\n",
            ),
        ]);
        let mut compare =
            CompareView::of(Versions, "Yard.hor", COMMON, mine.as_str()).with_sides([
                CompareSide::new("HEAD", "a day ago"),
                CompareSide::new("Now", "as it is on disk"),
            ]);
        compare.set_editable(true);
        if compare.shows_values() {
            compare.toggle_values();
        }
        let mut merge = MergeView::new();
        let sides = [
            CompareSide::new("main", "your branch"),
            CompareSide::new("lamps", "what comes in"),
            CompareSide::new("Before", "what both began with"),
        ];
        merge.open("Yard.hor", MergeTexts::of(COMMON, &mine, &theirs), sides);

        let mut ui = Ui::new();
        let (compare, merge) = (ui.add(compare), ui.add(merge));
        for id in [compare, merge] {
            ui.set_font(id, Some(Font::mono()));
        }
        ui.set_focus(Some(merge));
        Self { ui, compare, merge }
    }

    fn with(&mut self, act: impl FnOnce(&mut CompareView<Versions>)) {
        if let Some(view) = self.ui.get_mut(self.compare) {
            act(view);
        }
    }
}

impl GalleryScene for ToolTexts {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let edge = 24.0;
        let room = ctx.viewport;
        let high = ((room.height - 64.0 - 72.0 - edge) * 0.5).max(160.0);
        for (at, id) in [self.compare, self.merge].into_iter().enumerate() {
            let place = Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(edge, 64.0 + at as f32 * (high + edge)),
                size: vec2(room.width - edge * 2.0, high),
                ..Style::default()
            };
            self.ui.set_style(id, place);
        }
        if ctx.input.pressed(Key::F2) {
            self.with(|view| {
                let look = view.look();
                view.set_look(CompareLook {
                    unified: !look.unified,
                    ..look
                });
            });
        }
        if ctx.input.pressed(Key::F4) {
            self.with(|view| {
                view.toggle_values();
            });
        }
        self.ui.update(ctx.input, room, dt);
        self.ui.drain_actions().for_each(drop);
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [
            ("Alt+1 to Alt+4", "decide the conflict"),
            ("Alt+F5", "the next change or conflict"),
            ("F2", "one text or two"),
            ("F4", "the values instead of the lines"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
