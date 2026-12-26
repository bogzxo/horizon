use super::{GalleryScene, Rng};
use horizon::input::Phase;
#[cfg(not(target_arch = "wasm32"))]
use horizon::terminal::host::{PtyTerminalProcess, TerminalProcessConfig};
#[cfg(target_arch = "wasm32")]
use horizon::terminal::program::{LineHost, LineProgram, LineWriter};
use horizon::ui::terminal_widget::TerminalWidget;
use horizon::ui::{
    dialogs::Dialog,
    lists::{StringListBox, list_box_strings},
    pickers::ArtPicker,
    skin::{SkinPack, SkinState},
};
use horizon::{
    layout::Style,
    particles::CpuParticleSimulator,
    prelude::*,
    tilemap::{TileDrawOptions, TileFlip, TileMap},
    ui::{
        Action, Ui, WidgetId,
        controls::{Button, Slider, TextBox},
        skin::Skin,
    },
};

fn caption(f: &mut Frame, line: &str) {
    let _ = f
        .ui_canvas
        .text(&Font::ui(), line, vec2(26., 86.), 18., Color::WHITE);
}

pub struct Hive {
    world: World,
    hive: EntityId,
    bugs: Vec<(EntityId, Vec2, f32)>,
    rng: Rng,
    clock: f32,
    total: usize,
}
impl Hive {
    pub fn new(seed: u64) -> Self {
        let mut world = World::new();
        let hive = world.spawn("Hive");
        Self {
            world,
            hive,
            bugs: Vec::new(),
            rng: Rng::new(seed),
            clock: 0.,
            total: 0,
        }
    }
}
impl GalleryScene for Hive {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        let center = if ctx.input.button(MouseButton::Left).down {
            ctx.input.mouse
        } else {
            ctx.viewport.center()
        };
        self.world.set_world_position(self.hive, center);
        self.clock += dt;
        if ctx.input.pressed(Key::Space) {
            self.clock += 1.;
        }
        while self.clock >= 0.1 {
            self.clock -= 0.1;
            self.total += 1;
            let id = self
                .world
                .spawn_child(self.hive, format!("Bug {}", self.total))
                .expect("live hive");
            let a = self.rng.range_f32(0., std::f32::consts::TAU);
            self.bugs.push((
                id,
                Vec2::from_angle(a) * self.rng.range_f32(30., 100.),
                self.rng.range_f32(1., 4.),
            ));
        }
        self.bugs.retain_mut(|(id, v, ttl)| {
            *ttl -= dt;
            if *ttl <= 0. {
                self.world.destroy(*id);
                return false;
            }
            self.world.entity_mut(*id).unwrap().transform_mut().position += *v * dt;
            true
        });
        self.world.update(dt);
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let kids = self.world.children_of(self.hive).unwrap();
        f.ui_canvas.circle(
            self.world.world_position(self.hive).unwrap(),
            16.,
            Color::rgb(1., 0.5, 0.15),
        );
        for (i, &id) in kids.iter().enumerate() {
            let p = self.world.world_position(id).unwrap();
            f.ui_canvas.circle(p, 4., Color::rgb(1., 0.82, 0.18));
            if i < 12 {
                let _ = f.ui_canvas.text(
                    &Font::ui(),
                    &format!(
                        "  └ {}  ({:.0}, {:.0})",
                        self.world.entity(id).unwrap().name,
                        p.x,
                        p.y
                    ),
                    vec2(26., 130. + i as f32 * 21.),
                    15.,
                    Color::WHITE,
                );
            }
        }
        caption(
            f,
            &format!(
                "Hive   {} children   {} retired     Drag to move the parent   Space to hatch ten",
                kids.len(),
                self.total - kids.len()
            ),
        );
    }
}

const CAPACITY: usize = 65536;
pub struct Sparks {
    cpu: CpuParticleSimulator,
    // Only new emissions are staged here. The GPU owns all subsequent motion.
    staging: CpuParticleSimulator,
    device: Option<std::sync::Arc<horizon::particles::GpuParticleSimulator>>,
    cursor: u32,
    occupied: u32,
    error: Option<String>,
    auto: bool,
    elapsed: f32,
}
impl Sparks {
    pub fn new(seed: u64) -> Self {
        let mut cpu = CpuParticleSimulator::with_seed(CAPACITY, seed);
        cpu.set_gravity(vec2(0., 600.));
        Self {
            cpu,
            staging: CpuParticleSimulator::with_seed(CAPACITY, seed),
            device: None,
            cursor: 0,
            occupied: 0,
            error: None,
            auto: false,
            elapsed: 1.5,
        }
    }
    fn upload(&mut self, ctx: &Scene2DContext<'_>) -> Result<(), String> {
        use horizon::{graphics::GraphicsDevice, particles::GpuParticleSimulator};
        let dev = ctx
            .world
            .resources
            .get::<GraphicsDevice>()
            .ok_or("missing GPU device")?;
        if self.device.as_ref().is_none_or(|s| !s.device_matches(dev)) {
            self.device = Some(std::sync::Arc::new(
                GpuParticleSimulator::new(dev.clone(), CAPACITY as _).map_err(|e| e.to_string())?,
            ));
            self.cursor = 0;
            self.occupied = 0;
        }
        self.staging.update(0.);
        let states = self.staging.states();
        self.device
            .as_ref()
            .unwrap()
            .upload_states_at(self.cursor, states)
            .map_err(|e| e.to_string())?;
        self.cursor = (self.cursor + states.len() as u32) % CAPACITY as u32;
        self.occupied = (self.occupied + states.len() as u32).min(CAPACITY as u32);
        Ok(())
    }
}
impl GalleryScene for Sparks {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        let input = ctx.input;
        if input.pressed(Key::G) {
            let g = if self.cpu.gravity() == Vec2::ZERO {
                vec2(0., 600.)
            } else {
                Vec2::ZERO
            };
            self.cpu.set_gravity(g);
        }
        if input.pressed(Key::F) {
            self.auto = !self.auto;
        }
        self.elapsed += dt;
        let centre = ctx.viewport.center();
        let paired = input.pressed(Key::Space) || (self.auto && self.elapsed >= 1.5);
        if paired {
            self.elapsed = 0.;
            let dx = ctx.viewport.width * 0.25;
            self.cpu.add_burst(centre + vec2(-dx, -100.), 4000, 350.);
            self.staging.add_burst(centre + vec2(dx, -100.), 4000, 350.);
        }
        let left = input.mouse.x < centre.x;
        let sim = if left {
            &mut self.cpu
        } else {
            &mut self.staging
        };
        let burst = input.button(MouseButton::Left).pressed;
        let fountain = input.button(MouseButton::Right).down;
        if burst {
            sim.add_burst(input.mouse, 8000, 500.);
        }
        if fountain {
            sim.add_cone(input.mouse, -Vec2::Y, std::f32::consts::FRAC_PI_6, 64, 700.);
        }
        if paired || (!left && (burst || fountain)) {
            self.error = self.upload(ctx).err();
            self.staging.clear();
        }
        self.cpu.update(dt);
    }
    fn render_world(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame) {
        use horizon::{
            particles::{ParticleStyle, draw_particles},
            presentation::GpuParticles2D,
        };
        let cpu = ParticleStyle::default()
            .with_size(1.5)
            .with_colors(Color::rgb(1., 0.8, 0.3), Color::rgb(0.5, 0.1, 0.));
        draw_particles(&mut f.canvas, self.cpu.prepare().1, &cpu);
        if let Some(sim) = &self.device {
            let gpu = ParticleStyle::default()
                .with_size(1.5)
                .with_colors(Color::rgb(0.5, 0.9, 1.), Color::rgb(0., 0.1, 0.5));
            f.presentation.push_particles(
                GpuParticles2D::new(sim.clone(), self.occupied, gpu)
                    .with_step(self.cpu.max_age(), self.cpu.gravity()),
            );
        }
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        caption(
            f,
            &format!(
                "CPU left {}    GPU right    G gravity {}    F autobomb {}    Space paired burst    Left burst / hold right fountain    {}",
                self.cpu.count(),
                self.cpu.gravity() != Vec2::ZERO,
                self.auto,
                self.error.as_deref().unwrap_or("")
            ),
        );
    }
    fn controls(&self) -> Vec<super::Control> {
        [
            ("Left click", "explosion"),
            ("Hold right", "fountain"),
            ("G", "gravity"),
            ("F", "autobomb"),
            ("Space", "paired burst"),
        ]
        .into_iter()
        .map(|(input, action)| super::Control { input, action })
        .collect()
    }
}

pub struct Town {
    map: TileMap,
    tiles: Image,
    clouds: Image,
    cam: Camera2D,
    boxes: Vec<horizon::tilemap::TileMapBox>,
    show_boxes: bool,
    street: bool,
    marks: Vec<(Vec2, String)>,
    pointer: Vec2,
}
impl Town {
    pub fn new() -> Self {
        Self::load(true)
    }
    fn load(street: bool) -> Self {
        let source = if street {
            super::worlds::source().expect("embedded world")
        } else {
            super::probes::map_source()
        };
        let mut map = TileMap::load_from_content(&source, "town.tmx").expect("town.tmx");
        let decode = |bytes: &[u8]| {
            Image::decode(bytes, horizon::graphics::Filter::Nearest).expect("town image")
        };
        let (tiles, clouds) = if street {
            (
                decode(include_bytes!(
                    "../../../Horizon.Testing/Assets/examples/world/tiles_albedo.png"
                )),
                decode(include_bytes!(
                    "../../../Horizon.Testing/Assets/examples/world/clouds.png"
                )),
            )
        } else {
            (
                decode(include_bytes!(
                    "../../../Horizon.Testing/Assets/examples/checks/tilemap/tiles.png"
                )),
                decode(include_bytes!(
                    "../../../Horizon.Testing/Assets/examples/checks/tilemap/clouds.png"
                )),
            )
        };
        let mut cam = Camera2D::new(vec2(400., 225.));
        cam.pixel_snap = 1.;
        cam.position = if street {
            map.min() + vec2(map.size().x / 2., 10. * map.tile_size.y)
        } else {
            vec2(160., 96.)
        };
        map.parallax_origin = cam.position;
        let boxes = map.build_colliders(None);
        let mut marks = Vec::new();
        for kind in ["light", "spawn", "zone"] {
            map.dispatch_objects(|objects| {
                objects.of_class(kind, |o| marks.push((o.position, o.name.clone())));
            });
        }
        Self {
            map,
            tiles,
            clouds,
            cam,
            street,
            boxes,
            show_boxes: true,
            marks,
            pointer: Vec2::ZERO,
        }
    }
}
impl GalleryScene for Town {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if ctx.input.pressed(Key::M) {
            *self = Self::load(!self.street);
        }
        let key = |k| ctx.input.down(k) as u8 as f32;
        if self.street {
            self.cam.view_size = ctx.viewport.size() / 3.;
        }
        self.cam.position += vec2(
            key(Key::Right) - key(Key::Left),
            key(Key::Up) - key(Key::Down),
        ) * 180.
            * dt;
        let centre = self.map.min() + self.map.size() * 0.5;
        let span = (self.map.size() - self.cam.view_size).max(Vec2::ZERO) * 0.5;
        self.cam.position = self.cam.position.clamp(centre - span, centre + span);
        self.map.time += dt;
        if ctx.input.pressed(Key::F)
            && let Some(front) = self.map.find_layer_mut("front")
        {
            front.visible = !front.visible;
        }
        if ctx.input.pressed(Key::B) {
            self.show_boxes = !self.show_boxes;
        }
        self.pointer = self.cam.screen_to_world(ctx.input.mouse, ctx.viewport);
        let centre_edit = ctx.input.pressed(Key::T);
        if centre_edit || ctx.input.button(MouseButton::Left).pressed {
            let (x, y) = self.map.world_to_tile(if centre_edit {
                self.cam.position
            } else {
                self.pointer
            });
            let (name, crate_gid) = if self.street {
                ("solid", 13)
            } else {
                ("decor", 2)
            };
            if let Some(layer) = self.map.find_layer_mut(name)
                && let Some((gid, _)) = layer.get_tile_gid(x, y)
                && layer.set_tile(x, y, if gid == 0 { crate_gid } else { 0 }, TileFlip::NONE)
            {
                self.boxes = self.map.build_colliders(None);
            }
        }
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, f: &mut Frame) {
        let mut resolve = |path: &str| {
            Some(if path.ends_with("clouds.png") {
                self.clouds.clone()
            } else if path.ends_with("tiles.png") || path.ends_with("tiles_albedo.png") {
                self.tiles.clone()
            } else {
                panic!("unpacked image {path}")
            })
        };
        let opts = TileDrawOptions::default()
            .with_view(self.cam.bounds())
            .with_camera_center(self.cam.position)
            .with_elapsed_seconds(self.map.time);
        f.transformed(self.cam.transform(ctx.viewport), |world| {
            for front in [false, true] {
                self.map.draw_to_canvas(
                    &mut world.canvas,
                    &mut resolve,
                    opts.with_foreground(Some(front)),
                );
            }
            let (x, y) = self.map.world_to_tile(self.pointer);
            let min = self.map.tile_to_world(x, y) - self.map.tile_size / 2.;
            world.canvas.stroke_rect(
                Rect::new(min.x, min.y, self.map.tile_size.x, self.map.tile_size.y),
                0.,
                0.8,
                Color::WHITE,
            );
            if self.show_boxes {
                for b in &self.boxes {
                    world.canvas.stroke_rect(
                        Rect::new(b.min.x, b.min.y, b.size.x, b.size.y),
                        0.,
                        0.6,
                        Color::rgba(0.2, 1., 0.5, 0.8),
                    );
                }
                for (at, _) in &self.marks {
                    world.canvas.circle(*at, 2., Color::rgb(1., 0.6, 0.1));
                }
            }
        });
    }
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let (x, y) = self.map.world_to_tile(self.pointer);
        let mut text = format!(
            "{}   M switch map   arrows pan   F front   B boxes ({})   click or T edit   tile {x},{y}",
            if self.street {
                "Street"
            } else {
                "Check fixture"
            },
            self.boxes.len()
        );
        use std::fmt::Write;
        for layer in &self.map.layers {
            if let Some(c) = layer.get_tile_resolved(&self.map, x, y) {
                let _ = write!(text, "   {} #{} {}", layer.name, c.tile.id, c.tile.class);
                if c.flip != TileFlip::NONE {
                    let _ = write!(text, " {:?}", c.flip);
                }
                if !c.tile.animation.is_empty() {
                    let _ = write!(text, " {} frames", c.tile.animation.len());
                }
            }
        }
        caption(f, &text);
        if self.show_boxes {
            for (at, name) in &self.marks {
                let _ = f.ui_canvas.text(
                    &Font::ui(),
                    name,
                    self.cam.world_to_screen(*at, ctx.viewport) + vec2(8., -18.),
                    14.,
                    Color::WHITE,
                );
            }
        }
    }
}

pub(crate) const PACKS: [&str; 8] = [
    "dead_revolver",
    "dragon",
    "flat",
    "ink",
    "kenney",
    "retro_windows",
    "scifi",
    "adventure",
];
const DRIFTERS: [&str; 9] = [
    "heart",
    "star",
    "heart_gem_blue",
    "star_purple",
    "click_star",
    "cursor_wait",
    "icon_sword",
    "icon_shield",
    "slot_filled",
];
#[path = "touch_log.rs"]
mod touch_log;

pub struct Panel {
    log: touch_log::TouchLog,
    ui: Ui,
    button: WidgetId,
    slider: WidgetId,
    field: WidgetId,
    clicks: usize,
    themed: bool,
    pack: usize,
    theme: usize,
    art: WidgetId,
    hold: WidgetId,
    double: WidgetId,
    reset: WidgetId,
    run: usize,
    list: WidgetId,
    popup: Option<WidgetId>,
    hold_since: Option<(u64, Vec2, f32)>,
    list_drag: Option<(u64, f32, f32)>,
    menus: usize,
    doubles: usize,
    double_time: f32,
    row_clicks: usize,
    drifters: Vec<(Image, Rect)>,
    status: String,
}
fn place(ui: &mut Ui, id: WidgetId, y: f32) {
    ui.set_style(
        id,
        Style {
            size: vec2(320., 46.),
            position: vec2(30., y),
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            ..Default::default()
        },
    );
}
impl Panel {
    pub fn new(themed: bool) -> Self {
        let mut ui = Ui::new();
        let button = ui.add(Button::new(if themed { "Next theme" } else { "Tap here" }));
        let slider = ui.add(Slider::new(0., 100., 50.));
        let field = ui.add(TextBox::new(if themed { "Edit me" } else { "" }));
        place(&mut ui, button, 135.);
        place(&mut ui, slider, 200.);
        place(&mut ui, field, 265.);
        let hold = ui.add(Button::new("Hold or right click me"));
        let double = ui.add(Button::new("Double click me"));
        let reset = ui.add(Button::new("Reset counters"));
        place(&mut ui, reset, 460.);
        let list = ui.add(list_box_strings((1..=24).map(|n| format!("Row {n}"))));
        let art = ui.add(ArtPicker::new(Vec::new()));
        place(&mut ui, hold, 330.);
        place(&mut ui, double, 395.);
        for id in [hold, double, list, reset] {
            ui.set_visible(id, !themed);
        }
        ui.set_visible(art, themed);
        let mut this = Self {
            pack: 0,
            theme: 0,
            art,
            hold,
            double,
            reset,
            run: 0,
            list,
            popup: None,
            hold_since: None,
            list_drag: None,
            menus: 0,
            doubles: 0,
            double_time: 1.,
            row_clicks: 0,
            log: Default::default(),
            drifters: Vec::new(),
            ui,
            button,
            slider,
            field,
            clicks: 0,
            themed,
            status: String::new(),
        };
        if themed {
            this.apply();
        }
        this
    }
    fn apply(&mut self) {
        if let Err(e) = self.load_skin() {
            Skin::remove(&mut self.ui);
            self.ui
                .get_mut::<ArtPicker>(self.art)
                .unwrap()
                .set_entries(Vec::new());
            self.status = format!("Skin load failed: {e}");
        }
    }
    fn load_skin(&mut self) -> Result<(), String> {
        let pack = PACKS[self.pack];
        let path = format!("Assets/uix/{pack}/skin.hor");
        let base = SkinPack::load(&path, &crate::art::Art).map_err(|e| e.to_string())?;
        let mut themes: Vec<_> = base.theme_names().map(str::to_owned).collect();
        if let Some(default) = base.theme_name {
            themes.retain(|n| n != &default);
            themes.insert(0, default);
        }
        if themes.is_empty() {
            return Err(format!("{pack} has no theme"));
        }
        let theme = &themes[self.theme % themes.len()];
        let skin =
            Skin::load_themed(&path, &crate::art::Art, Some(theme)).map_err(|e| e.to_string())?;
        let entries = crate::art::entries(skin.pack(), skin.renderer())?;
        let count = entries.len();
        self.ui
            .get_mut::<ArtPicker>(self.art)
            .unwrap()
            .set_entries(entries);
        skin.apply(&mut self.ui);
        self.status = format!("{pack} / {theme}   {count} previews   S skin   T theme");
        if self.drifters.is_empty() || self.pack == 0 {
            let bg = if self.pack == 0 {
                skin
            } else {
                Skin::load("Assets/uix/dead_revolver/skin.hor", &crate::art::Art)
                    .map_err(|e| e.to_string())?
            };
            self.drifters = DRIFTERS
                .iter()
                .filter_map(|name| {
                    bg.renderer()
                        .resolve(name, SkinState::Normal)
                        .map(|s| (s.image.clone(), s.source))
                })
                .collect();
            if self.drifters.is_empty() {
                return Err("No background sprites resolved".into());
            }
        }
        Ok(())
    }
    fn gestures(&mut self, ctx: &Scene2DContext<'_>, dt: f32) {
        self.double_time += dt;
        if let Some(id) = self.popup {
            if self.ui.get::<Dialog>(id).is_some_and(|d| !d.is_open()) {
                self.ui.set_modal(id, false);
                self.ui.remove(id);
                self.popup = None;
            }
            return;
        }
        let mut open = false;
        for event in ctx.input.events() {
            let InputEvent::Pointer(p) = &event.event else {
                continue;
            };
            match p.phase {
                Phase::Down
                    if self
                        .ui
                        .bounds(self.hold)
                        .is_some_and(|b| b.contains(p.position)) =>
                {
                    if p.button == MouseButton::Right {
                        open = true;
                    } else {
                        self.hold_since = Some((p.id, p.position, 0.));
                    }
                }
                Phase::Down
                    if self
                        .ui
                        .bounds(self.list)
                        .is_some_and(|b| b.contains(p.position)) =>
                {
                    self.list_drag = Some((
                        p.id,
                        p.position.y,
                        self.ui.get::<StringListBox>(self.list).unwrap().scroll_y(),
                    ));
                }
                Phase::Move => {
                    if self.hold_since.is_some_and(|(id, start, _)| {
                        p.id == id && start.distance(p.position) > 10.
                    }) {
                        self.hold_since = None;
                    }
                    if let Some((id, y, offset)) = self.list_drag
                        && id == p.id
                        && (y - p.position.y).abs() > 8.
                    {
                        self.ui.cancel_capture();
                        self.ui
                            .get_mut::<StringListBox>(self.list)
                            .unwrap()
                            .set_scroll_y(offset + y - p.position.y);
                    }
                }
                Phase::Up | Phase::Cancel => {
                    if self.hold_since.is_some_and(|(id, _, _)| id == p.id) {
                        self.hold_since = None;
                    }
                    if self.list_drag.is_some_and(|(id, _, _)| id == p.id) {
                        self.list_drag = None;
                    }
                }
                _ => {}
            }
        }
        if !ctx.input.focused {
            self.hold_since = None;
            self.list_drag = None;
        }
        if let Some((_, _, elapsed)) = &mut self.hold_since {
            *elapsed += dt;
            open |= *elapsed >= 0.55;
        }
        if open {
            self.menus += 1;
            self.log.note(format!("Menu {}", self.menus));
            self.hold_since = None;
            self.ui.cancel_capture();
            let id = self.ui.add(Dialog::info(
                "Hold menu",
                format!("Opened {} times", self.menus),
            ));
            self.ui.set_modal(id, true);
            self.ui.set_focus(Some(id));
            self.popup = Some(id);
        }
    }
}
impl GalleryScene for Panel {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        let wide = ctx.viewport.width >= 730.;
        let pos = if wide {
            vec2(380., 135.)
        } else {
            vec2(30., if self.themed { 330. } else { 525. })
        };
        let id = if self.themed { self.art } else { self.list };
        self.ui.set_style(
            id,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: pos,
                size: vec2(
                    (ctx.viewport.width - pos.x - 30.).max(140.),
                    (ctx.viewport.height - pos.y - 28.).max(130.),
                ),
                ..Default::default()
            },
        );
        self.ui.update(ctx.input, ctx.viewport, dt);
        if !self.themed {
            for event in ctx.input.events() {
                self.log.observe(event);
            }
            self.gestures(ctx, dt);
        }
        let keys = self.themed
            && self.ui.focused() != Some(self.field)
            && self.ui.focused() != Some(self.art);
        let mut change = keys && ctx.input.pressed(Key::T);
        if keys && ctx.input.pressed(Key::S) {
            self.pack = (self.pack + 1) % PACKS.len();
            self.theme = 0;
            self.apply();
        }
        for (id, action) in self.ui.drain_actions().collect::<Vec<_>>() {
            match action {
                Action::Pressed if id == self.button => {
                    self.clicks += 1;
                    if !self.themed {
                        self.log.note(format!("Tap {}", self.clicks));
                    }
                    change |= self.themed;
                }
                Action::Pressed if id == self.double => {
                    self.run = if self.double_time < 0.4 {
                        self.run + 1
                    } else {
                        1
                    };
                    if self.run == 2 {
                        self.doubles += 1;
                    }
                    self.double_time = 0.;
                    self.log.note(format!(
                        "Click {} of a run, {} double clicks",
                        self.run, self.doubles
                    ));
                }
                Action::Pressed if id == self.reset => {
                    self.log = Default::default();
                    self.run = 0;
                    self.double_time = 1.;
                    self.doubles = 0;
                    self.menus = 0;
                    self.clicks = 0;
                    self.row_clicks = 0;
                    self.log.note("Counters reset".into());
                }
                Action::Changed if !self.themed && id == self.slider => self.log.note(format!(
                    "Slider {:.0}",
                    self.ui.get::<Slider>(id).unwrap().value
                )),
                Action::Changed if !self.themed && id == self.field => self.log.note(format!(
                    "Box says {:?}",
                    self.ui.get::<TextBox>(id).unwrap().text()
                )),
                Action::Submitted(text) if !self.themed && id == self.field => {
                    self.log.note(format!("Box submitted {text:?}"))
                }
                Action::Selected(row) if id == self.list => {
                    self.row_clicks += 1;
                    self.log.note(format!("Row {} selected", row + 1));
                }
                Action::Submitted(name) if id == self.art => {
                    self.status = format!("Selected {name}")
                }
                _ => {}
            }
        }
        if change {
            self.theme += 1;
            self.apply();
        }
        if !self.themed {
            self.status = format!(
                "{} doubles   {} menus   {} row clicks   pinch {:.2}",
                self.doubles,
                self.menus,
                self.row_clicks,
                ctx.input.gestures().pinch_factor()
            );
        }
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        for (i, (image, source)) in self.drifters.iter().cycle().take(36).enumerate() {
            let t = ctx.time as f32;
            let pos = vec2(
                (i as f32 * 183.5 + t * 24.) % ctx.viewport.width.max(1.),
                (i as f32 * 87.3 + t * 13.) % ctx.viewport.height.max(1.),
            );
            frame.canvas.sprite(
                image,
                *source,
                Rect::from_min_size(pos, source.size() * 3.),
                Color::WHITE.with_alpha(0.35),
            );
        }
    }
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        f.draw_ui(&mut self.ui);
        caption(
            f,
            &format!(
                "{}   {} taps    {:.0} %    {}    {} touches    wheel {:.1}    {:?}",
                self.status,
                self.clicks,
                self.ui.get::<Slider>(self.slider).unwrap().value,
                self.ui.get::<TextBox>(self.field).unwrap().text(),
                ctx.input.touch_count(),
                ctx.input.scroll.y,
                ctx.input.modifiers
            ),
        );
        if !self.themed {
            let _ = f.ui_canvas.text(
                &Font::ui(),
                &self.log.summary(),
                vec2(26., 110.),
                14.,
                Color::WHITE,
            );
        }
        for t in ctx.input.touches() {
            f.ui_canvas.circle(
                t.position,
                12. + t.pressure * 18.,
                Color::rgba(0.2, 0.8, 1., 0.55),
            );
            let _ = f.ui_canvas.text(
                &Font::ui(),
                &format!("#{}  {:.0}, {:.0}", t.id, t.position.x, t.position.y),
                t.position,
                16.,
                Color::WHITE,
            );
        }
    }
}

/// What the terminal of the page runs: it says back what it is given.
#[cfg(target_arch = "wasm32")]
struct Prompt;

#[cfg(target_arch = "wasm32")]
impl LineHost for Prompt {
    fn greeting(&self) -> String {
        "There is no shell in a browser. What you type is said back.\n".to_owned()
    }

    fn prompt(&self) -> String {
        "\u{1b}[36m>\u{1b}[0m ".to_owned()
    }

    fn line(&mut self, given: &str, out: &mut LineWriter) {
        if !given.trim().is_empty() {
            out.write(&format!("{given}\n"));
        }
    }
}

pub struct Shell {
    ui: Ui,
    id: WidgetId,
    status: String,
}
impl Shell {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let mut term = TerminalWidget::new(80, 24);
        #[cfg(target_arch = "wasm32")]
        let status = {
            term.attach_program(Box::new(LineProgram::new(Prompt)));
            "A prompt in the page, since a browser starts no shell".to_owned()
        };
        #[cfg(not(target_arch = "wasm32"))]
        let status = {
            let command = if cfg!(windows) {
                std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
            } else {
                std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
            };
            term.set_shell_command("", &command);
            match PtyTerminalProcess::spawn(TerminalProcessConfig {
                command: command.clone(),
                ..Default::default()
            }) {
                Ok(p) => {
                    term.attach_process(p);
                    command
                }
                Err(e) => format!("{command}: {e}"),
            }
        };
        let id = ui.add(term);
        ui.set_focus(Some(id));
        Self { ui, id, status }
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Shell {
    fn drop_target(&self, at: Vec2) -> bool {
        self.ui.hit_test(at) == Some(self.id)
            && self.ui.get::<TerminalWidget>(self.id).is_some_and(|term| {
                term.transport_attached()
                    && term.ended_with().is_none()
                    && term.transport_error().is_none()
            })
    }
}
impl GalleryScene for Shell {
    #[cfg(not(target_arch = "wasm32"))]
    fn file_hovered(&mut self, at: Vec2, files: usize) {
        let count = (files > 0 && self.drop_target(at)).then_some(files);
        if let Some(term) = self.ui.get_mut::<TerminalWidget>(self.id)
            && term.drag_hover() != count
        {
            term.set_drag_hover(count);
            self.ui.invalidate();
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn file_dropped(&mut self, at: Vec2, path: &std::path::Path) {
        if self.drop_target(at)
            && self
                .ui
                .get_mut::<TerminalWidget>(self.id)
                .is_some_and(|term| term.drop_path(path))
        {
            self.ui.set_focus(Some(self.id));
            self.ui.invalidate();
        }
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        let size = (ctx.viewport.size() - vec2(40., 140.)).max(vec2(100., 60.));
        self.ui.set_style(
            self.id,
            Style {
                size,
                position: vec2(20., 115.),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        self.ui.update(ctx.input, ctx.viewport, dt);
        if let Some(error) = self
            .ui
            .get::<TerminalWidget>(self.id)
            .and_then(|t| t.transport_error())
        {
            self.status = error.to_owned();
        }
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        f.draw_ui(&mut self.ui);
        caption(f, &self.status);
        #[cfg(target_arch = "wasm32")]
        if let Some(canvas) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("horizon-canvas"))
            .filter(|e| e.has_attribute("data-workflow"))
            && let Some(term) = self.ui.get::<TerminalWidget>(self.id)
        {
            let source = term.source();
            let first = source.scrollback_len();
            let screen = (first..first + source.rows())
                .filter_map(|i| source.row(i).map(|row| row.text(0, source.columns(), true)))
                .collect::<Vec<_>>()
                .join("\n");
            if canvas.get_attribute("data-terminal-screen").as_deref() != Some(screen.as_str()) {
                let _ = canvas.set_attribute("data-terminal-screen", &screen);
            }
        }
    }
}
