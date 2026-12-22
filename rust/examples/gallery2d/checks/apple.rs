//! Portable interaction cases from Horizon.Testing/Checks/AppleUiCheck.cs.
use crate::{
    GalleryScene,
    harness::Script,
    ui_check::{CheckState, SCREEN, UiCheckScene},
};
use horizon::{
    prelude::*,
    tween::{UICorners, UISpring, UISpring2D},
};
use horizon_ui::{
    choices::{TabItem, TabStrip},
    panels::{ProxyEvent, TabEvent, TitleBar},
};
use horizon_ui::{
    compositor::{ModuleId, UiCompositor},
    dialogs::{Dialog, DialogChoice, DialogMode},
    prelude::*,
    visual::SlideDirection,
};
const DOCUMENT: &str = "/workspace/src/PlayerController.cs";
struct Apple {
    bar: WidgetId,
    pill: WidgetId,
    tabs: WidgetId,
    menus: usize,
    cancelled: usize,
    dragged: bool,
    dropped: String,
    moved: usize,
    tab_cancelled: bool,
    torn: Option<usize>,
    compositor: UiCompositor,
    module: ModuleId,
    drawer: WidgetId,
    sheet: Option<WidgetId>,
    moving: bool,
    shook: bool,
}
impl Apple {
    fn ui(&self) -> &Ui {
        &self.compositor.module(self.module).unwrap().ui
    }
    fn ui_mut(&mut self) -> &mut Ui {
        &mut self.compositor.module_mut(self.module).unwrap().ui
    }
    fn proxy(&self) -> Rect {
        let ui = self.ui();
        ui.get::<TitleBar>(self.bar)
            .unwrap()
            .proxy_bounds(&Font::ui(), ui.bounds(self.bar).unwrap())
    }
    fn title(&self) -> Rect {
        let ui = self.ui();
        ui.get::<TitleBar>(self.bar)
            .unwrap()
            .title_painted_bounds(&Font::ui(), ui.bounds(self.bar).unwrap())
    }
    fn tab(&self, index: usize) -> Vec2 {
        let ui = self.ui();
        let strip = ui.get::<TabStrip<String>>(self.tabs).unwrap();
        self.compositor.module(self.module).unwrap().to_screen(
            strip
                .tab_bounds(&Font::ui(), ui.bounds(self.tabs).unwrap(), index)
                .center(),
        )
    }
    fn proxy_center(&self) -> Vec2 {
        self.compositor
            .module(self.module)
            .unwrap()
            .to_screen(self.proxy().center())
    }
    fn dialog(&self) -> Option<&Dialog> {
        self.ui().get::<Dialog>(self.sheet?)
    }
}
impl CheckState for Apple {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }
    fn after_update(&mut self, _: f32) {
        let bar = self.bar;
        let tabs = self.tabs;
        for event in self
            .ui_mut()
            .get_mut::<TitleBar>(bar)
            .unwrap()
            .take_proxy_events()
        {
            match event {
                ProxyEvent::Menu(_) => self.menus += 1,
                ProxyEvent::Drag(path, _) => self.dragged |= path == DOCUMENT,
                ProxyEvent::Drop(path, _) => self.dropped = path,
                ProxyEvent::Cancel => self.cancelled += 1,
            }
        }
        for event in self
            .ui_mut()
            .get_mut::<TabStrip<String>>(tabs)
            .unwrap()
            .take_tab_events()
        {
            match event {
                TabEvent::Moved { from, to } if from != to => self.moved += 1,
                TabEvent::TearOff { index, .. } => self.torn = Some(index),
                TabEvent::Cancel => self.tab_cancelled = true,
                _ => {}
            }
        }
        let amount = self.ui().slide_amount(self.drawer);
        self.moving |= amount > 0. && amount < 1.;
        self.shook |= self
            .dialog()
            .is_some_and(|d| d.shake_offset_x().abs() > 0.05);
    }
}
pub fn scene() -> impl GalleryScene {
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(SCREEN.size());
    let module = compositor.create_named("Apple UI");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let mut title = TitleBar::new("PlayerController.cs");
    title.proxy_path = DOCUMENT.into();
    title.proxy_icon = "file-code".into();
    title.document_modified = true;
    title.caption = "Hex".into();
    let bar = ui.add(title);
    ui.set_style(
        bar,
        Style {
            anchor: Origin::Top,
            pivot: Some(Origin::Top),
            size: vec2(SCREEN.width, 44.),
            ..Default::default()
        },
    );
    let pill = ui.add_child(
        bar,
        Panel::new()
            .with_radius(11.)
            .with_color(Color::rgba(0.16, 0.20, 0.28, 0.72)),
    );
    ui.set_style(
        pill,
        Style {
            anchor: Origin::Center,
            pivot: Some(Origin::Center),
            size: vec2(180., 22.),
            ..Default::default()
        },
    );
    ui.add_child(pill, Label::new("Building 14/18"));
    ui.get_mut::<TitleBar>(bar).unwrap().center_accessory = Some(pill);
    let tabs = ui.add(TabStrip::new(
        ["Alpha.cs", "Beta.cs", "Gamma.cs"]
            .into_iter()
            .map(|n| TabItem::new(n.to_owned(), n))
            .collect(),
    ));
    ui.set_style(
        tabs,
        Style {
            anchor: Origin::Top,
            pivot: Some(Origin::Top),
            position: vec2(0., 48.),
            size: vec2(SCREEN.width, 38.),
            ..Default::default()
        },
    );
    let drawer = ui.add(Panel::new().with_radius(UICorners::concentric(16., 4.)));
    ui.set_style(
        drawer,
        Style {
            anchor: Origin::Left,
            pivot: Some(Origin::Left),
            size: vec2(200., 260.),
            ..Default::default()
        },
    );
    ui.visual_mut(drawer).unwrap().slide = SlideDirection::Left;
    ui.visual_mut(drawer).unwrap().slide_time = 0.14;
    ui.add_child(drawer, Button::new("Action"));
    let state = Apple {
        bar,
        pill,
        tabs,
        menus: 0,
        cancelled: 0,
        dragged: false,
        dropped: String::new(),
        moved: 0,
        tab_cancelled: false,
        torn: None,
        compositor,
        module,
        drawer,
        sheet: None,
        moving: false,
        shook: false,
    };
    let mut t = Script::<Apple>::new("Springs, drawers and sheets");
    t.check(
        "spring reversal preserves position and velocity and both springs converge",
        |_| {
            let mut spring = UISpring::new(0.);
            spring.set_target(1.);
            for _ in 0..6 {
                spring.step(1. / 60., 0.22, 0.85);
            }
            let (x, v) = (spring.value(), spring.velocity());
            spring.set_target(0.);
            let kept = v.abs() > 0.0001
                && (x - spring.value()).abs() < 0.0001
                && (v - spring.velocity()).abs() < 0.0001;
            let mut xy = UISpring2D::new(Vec2::ZERO);
            let target = vec2(100., -50.);
            xy.set_target(target);
            for _ in 0..240 {
                spring.step(1. / 60., 0.22, 0.85);
                xy.step(1. / 60., 0.22, 0.85);
            }
            kept && spring.is_settled()
                && xy.is_settled()
                && spring.value().abs() < 0.001
                && xy.value().distance(target) < 0.01
        },
    );
    t.check("concentric corners", |_| {
        (UICorners::concentric(16., 4.) - 12.).abs() < 0.001
    });
    let mut spring = UISpring::new(0.);
    spring.set_target(1.);
    for _ in 0..6 {
        spring.step(1. / 60., 0.22, 0.85);
    }
    spring.set_target(0.);
    let mut xy = UISpring2D::new(Vec2::ZERO);
    xy.set_target(vec2(100., -50.));
    let counts = horizon::measure_thread_allocations(|| {
        for _ in 0..240 {
            spring.step(1. / 60., 0.22, 0.85);
            xy.step(1. / 60., 0.22, 0.85);
        }
        std::hint::black_box((&spring, &xy));
    });
    if let Some(counts) = counts {
        t.check(
            &format!(
                "spring loop allocated {} times, {} bytes",
                counts.count, counts.bytes
            ),
            move |_| counts.count == 0 && counts.bytes == 0,
        );
    } else {
        t.skip(
            "spring allocation count",
            "Requires native --features allocation-counts.",
        );
    }
    t.wait();
    t.check("document title clears accessory", |s| {
        !s.proxy().is_empty()
            && s.title().width > 20.
            && s.title().right() <= s.ui().bounds(s.pill).unwrap().x + 0.5
    });
    t.click(Apple::proxy_center);
    t.wait();
    t.check("document icon opens ancestor menu", |s| s.menus == 1);
    t.cancel_drag(Apple::proxy_center, |s| s.proxy_center() + vec2(0., 120.));
    t.wait();
    t.check("Escape cancels proxy drag without drop", |s| {
        s.dragged && s.cancelled == 1 && s.dropped.is_empty() && s.menus == 1
    });
    t.run(|s| s.dragged = false);
    t.drag(
        Apple::proxy_center,
        |s| s.proxy_center() + vec2(0., 120.),
        0.,
    );
    t.wait();
    t.check("document drag delivers path on drop", |s| {
        s.dragged && s.dropped == DOCUMENT
    });
    t.run(|s| {
        let pill = s.pill;
        s.ui_mut().set_visible(pill, false);
    });
    t.wait();
    t.check("title remains visible after hiding the pill", |s| {
        !s.proxy().is_empty() && s.title().width > 20.
    });
    t.cancel_drag(|s| s.tab(0), |s| s.tab(1) + vec2(36., 0.));
    t.wait();
    t.check(
        "Escape cancels a tab reorder without losing the active document",
        |s| {
            let strip = s.ui().get::<TabStrip<String>>(s.tabs).unwrap();
            s.tab_cancelled
                && s.torn.is_none()
                && strip.active_tab().is_some_and(|tab| tab.id == "Alpha.cs")
                && strip
                    .tabs()
                    .iter()
                    .map(|t| t.id.as_str())
                    .eq(["Alpha.cs", "Beta.cs", "Gamma.cs"])
        },
    );
    t.run(|s| s.moved = 0);
    t.drag(|s| s.tab(0), |s| s.tab(1) + vec2(36., 0.), 0.);
    t.settle(0.25);
    t.check("drag swaps tabs and keeps active document", |s| {
        let strip = s.ui().get::<TabStrip<String>>(s.tabs).unwrap();
        s.moved > 0
            && strip.tabs().first().is_some_and(|t| t.label != "Alpha.cs")
            && strip
                .active()
                .and_then(|n| strip.tabs().get(n))
                .is_some_and(|t| t.label == "Alpha.cs")
    });
    t.drag(|s| s.tab(0), |s| s.tab(0) + vec2(20., 80.), 0.);
    t.wait();
    t.check("vertical tab drag tears off first tab", |s| {
        s.torn == Some(0)
    });
    t.settle(0.35);
    t.run(|s| {
        s.moving = false;
        let d = s.drawer;
        s.ui_mut().show(d, false, false);
    });
    t.settle(0.04);
    t.check("drawer has started closing", |s| {
        s.moving
            && !s.ui().is_wanted(s.drawer)
            && s.ui().visual(s.drawer).is_some_and(|v| v.sliding())
    });
    t.run(|s| {
        let d = s.drawer;
        s.ui_mut().show(d, true, false);
    });
    t.settle(1.5);
    t.check("reversed drawer settles open", |s| {
        s.ui().is_wanted(s.drawer)
            && s.ui().visual(s.drawer).is_some_and(|v| !v.sliding())
            && (s.ui().slide_amount(s.drawer) - 1.).abs() < 0.01
    });
    t.run(|s| {
        let sheet = Dialog::sheet(
            "Save changes?",
            "Your document has unsaved edits.",
            vec![DialogChoice::new("Save"), DialogChoice::new("Cancel")],
        )
        .with_top_bar_height(44.);
        let id = s.ui_mut().add(sheet);
        s.ui_mut().set_style(
            id,
            Style {
                size: SCREEN.size(),
                ..Default::default()
            },
        );
        s.sheet = Some(id);
    });
    t.wait();
    t.check("sheet opens under the title bar", |s| {
        s.dialog().is_some_and(|d| {
            let container =
                d.effective_container(s.ui().bounds(s.sheet.unwrap()).unwrap(), s.ui().viewport());
            let card = d.card_rect(&Font::ui(), container);
            d.is_open()
                && d.mode() == DialogMode::Sheet
                && (card.y - container.y - 44.).abs() < 0.1
                && (card.center().x - container.center().x).abs() < 0.1
        })
    });
    t.run(|s| {
        let id = s.sheet.unwrap();
        s.ui_mut().get_mut::<Dialog>(id).unwrap().shake();
    });
    t.settle(1.);
    t.check("shake moves the sheet and settles to zero", |s| {
        s.shook
            && s.dialog()
                .is_some_and(|d| d.is_open() && d.shake_offset_x().abs() < 0.05)
    });
    t.run(|s| {
        let id = s.sheet.unwrap();
        s.ui_mut().get_mut::<Dialog>(id).unwrap().close();
    });
    t.wait();
    t.check("sheet closes", |s| s.dialog().is_some_and(|d| !d.is_open()));
    UiCheckScene::new(state, t)
}
