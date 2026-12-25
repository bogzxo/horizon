//! Native capture accepts `--quit-after <seconds>` through the shared application schedule.
//! Northstar Revenue Ops: the 2D Horizon.UI port of `samples/SalesDashboard`.
//!
//! Uses real `horizon-ui` widgets (`TitleBar`, `MenuBar`, `TabStripView`, `Dropdown`,
//! `Toggle`, `Readout`, `Badge`, `ProgressBar`, `Meter`, `Graph`, `SegmentBar`,
//! `TextBox`, `TableView`, `NotificationFeed`, `StatusBar`, `Dialog`), live simulated
//! feed updates, CLI `--theme` / `--backdrop` / `--quit-after`, responsive resize
//! layout, and WebGPU frosted canvas backdrop fallback.

#[path = "sales_dashboard/data.rs"]
mod data;
#[path = "sales_dashboard/theme.rs"]
mod theme;

#[cfg(not(target_arch = "wasm32"))]
#[path = "desktop_support/trace.rs"]
mod desktop_trace;

use std::time::Duration;

use data::{CHANNEL_SHARES, REGIONS, SalesData, format_dollars};
use horizon::graphics::effects::GlassParams;

use horizon::prelude::*;
use horizon::ui::choices::{Align, CellStyle, TabItem, TabStrip};
use horizon::ui::controls::{Label, ProgressBar, TextBox, Toggle};
use horizon::ui::dialogs::{Dialog, DialogChoice, DialogOutcome};
use horizon::ui::display::{Badge, Graph, Meter, Readout, SegmentBar};
use horizon::ui::lists::{CellStyler, TabStripView, TableView};
use horizon::ui::menus::MenuBar;
use horizon::ui::panels::{Panel, StatusBar, window_action};
use horizon::ui::pickers::Selector;
use horizon::ui::theme::Tone;
use horizon::ui::work_cards::NotificationFeed;
use horizon::ui::{Action, Ui, WidgetId};
use theme::{BackdropKind, ThemeKind, build_palette, paint_backdrop_canvas};

const DASHBOARD_LAYOUT: &str = include_str!("../../samples/SalesDashboard/Assets/ui/dashboard.layout.hor");

const TITLE_BAR_H: f32 = 38.0;
const STATUS_BAR_H: f32 = 26.0;
const DOUBLE_CLICK_SECS: f64 = 0.45;
const LIVE_FEED_INTERVAL: f32 = 2.0;

const CMD_REFRESH: u64 = 1001;
const CMD_QUIT: u64 = 1002;
const CMD_BACKDROP_BASE: u64 = 2000;
const CMD_THEME_BASE: u64 = 3000;

struct Controls {
    title_bar: WidgetId,
    menu_bar: WidgetId,
    body: WidgetId,
    tabs: WidgetId,
    toolbar_card: WidgetId,
    region_sel: WidgetId,
    backdrop_sel: WidgetId,
    theme_sel: WidgetId,
    live_toggle: WidgetId,
    kpi_row: WidgetId,
    kpi_cards: [WidgetId; 4],
    arr_val: WidgetId,
    book_val: WidgetId,
    quota_prog: WidgetId,
    win_val: WidgetId,
    win_meter: WidgetId,
    cycle_val: WidgetId,
    mid_row: WidgetId,
    revenue_chart_card: WidgetId,
    monthly_graph: WidgetId,
    channel_mix_card: WidgetId,
    mix_stack: WidgetId,
    mix_title: WidgetId,
    channel_seg: WidgetId,
    channel_labels: [WidgetId; 4],
    channel_meters: [WidgetId; 4],
    pipeline_card: WidgetId,
    search_box: WidgetId,
    pipeline_table: WidgetId,
    notifications: WidgetId,
    status_bar: WidgetId,
    inspect_dialog: WidgetId,
    context_dialog: WidgetId,
}

struct StatusSlots {
    backdrop: usize,
    region: usize,
    feed: usize,
}

struct DashboardScene {
    ui: Ui,
    controls: Option<Controls>,
    status: StatusSlots,
    data: SalesData,
    active_theme: ThemeKind,
    requested_backdrop: BackdropKind,
    last_reduce_transparency: bool,
    submitted_backdrop: Option<(horizon::desktop::BackdropKind, bool, bool)>,
    active_backdrop: bool,
    live_feed_on: bool,
    live_feed_timer: f32,
    active_tab: usize,
    last_viewport: Vec2,
    layout_dirty: bool,
    maximized: bool,
    visible_deal_indices: Vec<usize>,
    last_table_click: Option<(usize, f64)>,
    context_account: Option<String>,
}

impl DashboardScene {
    fn new(theme: ThemeKind, backdrop: BackdropKind) -> Self {
        Self {
            ui: Ui::new(),
            controls: None,
            status: StatusSlots {
                backdrop: 0,
                region: 1,
                feed: 2,
            },
            data: SalesData::new(),
            active_theme: theme,
            requested_backdrop: backdrop,
            last_reduce_transparency: false,
            submitted_backdrop: None,
            active_backdrop: false,
            live_feed_on: false,
            live_feed_timer: 0.0,
            active_tab: 0,
            last_viewport: Vec2::ZERO,
            layout_dirty: true,
            maximized: false,
            visible_deal_indices: Vec::new(),
            last_table_click: None,
            context_account: None,
        }
    }

    fn c(&self) -> &Controls {
        self.controls.as_ref().expect("dashboard initialized")
    }

    fn load_scripted_controls(&mut self) -> Result<Controls, String> {
        let mut scripted = Ui::new();
        scripted.set_skin(Some(theme::flat_skin(self.active_theme)));
        scripted.load_layout(DASHBOARD_LAYOUT)?;
        let find = |ui: &Ui, name: &str| {
            ui.find(name)
                .ok_or_else(|| format!("Missing layout control {name}"))
        };
        let controls = Controls {
            title_bar: find(&scripted, "title_bar")?,
            menu_bar: find(&scripted, "menu_bar")?,
            body: find(&scripted, "body")?,
            tabs: find(&scripted, "tabs")?,
            toolbar_card: find(&scripted, "toolbar_card")?,
            region_sel: find(&scripted, "region_sel")?,
            backdrop_sel: find(&scripted, "backdrop_sel")?,
            theme_sel: find(&scripted, "theme_sel")?,
            live_toggle: find(&scripted, "live_toggle")?,
            kpi_row: find(&scripted, "kpi_row")?,
            kpi_cards: [
                find(&scripted, "arr_card")?,
                find(&scripted, "book_card")?,
                find(&scripted, "win_card")?,
                find(&scripted, "cycle_card")?,
            ],
            arr_val: find(&scripted, "arr_val")?,
            book_val: find(&scripted, "book_val")?,
            quota_prog: find(&scripted, "quota_prog")?,
            win_val: find(&scripted, "win_val")?,
            win_meter: find(&scripted, "win_meter")?,
            cycle_val: find(&scripted, "cycle_val")?,
            mid_row: find(&scripted, "mid_row")?,
            revenue_chart_card: find(&scripted, "revenue_chart_card")?,
            monthly_graph: find(&scripted, "monthly_graph")?,
            channel_mix_card: find(&scripted, "channel_mix_card")?,
            mix_stack: find(&scripted, "mix_stack")?,
            mix_title: find(&scripted, "mix_title")?,
            channel_seg: find(&scripted, "channel_seg")?,
            channel_labels: [
                find(&scripted, "ch_lbl_0")?,
                find(&scripted, "ch_lbl_1")?,
                find(&scripted, "ch_lbl_2")?,
                find(&scripted, "ch_lbl_3")?,
            ],
            channel_meters: [
                find(&scripted, "ch_meter_0")?,
                find(&scripted, "ch_meter_1")?,
                find(&scripted, "ch_meter_2")?,
                find(&scripted, "ch_meter_3")?,
            ],
            pipeline_card: find(&scripted, "pipeline_card")?,
            search_box: find(&scripted, "search_box")?,
            pipeline_table: find(&scripted, "pipeline_table")?,
            notifications: find(&scripted, "notifications")?,
            status_bar: find(&scripted, "status_bar")?,
            inspect_dialog: {
                let mut d = Dialog::info("Deal", "");
                d.close();
                let id = scripted.add(d);
                scripted.set_visible(id, false);
                scripted.set_z(id, 60);
                id
            },
            context_dialog: {
                let mut d = Dialog::popup("Deal", "", vec![DialogChoice::new("Close")]);
                d.close();
                let id = scripted.add(d);
                scripted.set_visible(id, false);
                scripted.set_z(id, 55);
                id
            },
        };
        // The authored HIDL leaves readout units and badge content to the
        // scene. Convert C# `font.size * scale` height px into Rust em px.
        for (id, size, unit, unit_size) in [
            (controls.arr_val, 0.24, "ARR", 0.13),
            (controls.book_val, 0.23, "/ $1.50M", 0.13),
            (controls.win_val, 0.24, "%", 0.14),
            (controls.cycle_val, 0.24, "days", 0.14),
        ] {
            let text_em = skin_text_em(&scripted, size);
            let unit_em = skin_text_em(&scripted, unit_size);
            let readout = scripted
                .get_mut::<Readout>(id)
                .ok_or("invalid KPI readout")?;
            readout.text_size = text_em;
            readout.unit_size = unit_em;
            readout.unit = unit.into();
        }
        for (name, text, icon, tone) in [
            ("arr_badge", "+18.2% YoY", "arrow-up", Tone::Success),
            ("cycle_badge", "-3.1 days vs Q3", "clock", Tone::Info),
        ] {
            let id = find(&scripted, name)?;
            let badge = scripted
                .get_mut::<Badge>(id)
                .ok_or_else(|| format!("Invalid badge {name}"))?;
            badge.text = text.into();
            badge.icon = icon.into();
            badge.tone = tone;
        }
        scripted
            .get_mut::<ProgressBar>(controls.quota_prog)
            .ok_or("invalid progress bar")?
            .show_text = false;
        self.ui = scripted;
        Ok(controls)
    }

    fn build_ui(&mut self) {
        let mut controls = self
            .load_scripted_controls()
            .unwrap_or_else(|e| panic!("Failed to bind layout: {e}"));
        let mut menu = MenuBar::new();
        let dash_idx = menu.add_menu_title("Dashboard");
        menu.add_item_action(dash_idx, "Recalculate Metrics", CMD_REFRESH, "Ctrl+R");
        menu.add_separator(dash_idx);
        menu.add_item_action(dash_idx, "Quit", CMD_QUIT, "Alt+F4");

        let bd_idx = menu.add_menu_title("Backdrop");
        for (i, bd) in BackdropKind::ALL.iter().enumerate() {
            menu.add_check_item(
                bd_idx,
                bd.label(),
                CMD_BACKDROP_BASE + i as u64,
                *bd == self.requested_backdrop,
                "",
            );
        }

        let th_idx = menu.add_menu_title("Theme");
        for (i, tk) in ThemeKind::ALL.iter().enumerate() {
            menu.add_check_item(
                th_idx,
                tk.menu_title(),
                CMD_THEME_BASE + i as u64,
                *tk == self.active_theme,
                "",
            );
        }

        *self
            .ui
            .get_mut::<MenuBar>(controls.menu_bar)
            .expect("menu_bar") = menu;
        let mut table_view = TableView::from_rows(
            vec![
                ("Account", 310.0),
                ("Region", 170.0),
                ("Stage", 160.0),
                ("Owner", 180.0),
                ("ACV", 150.0),
                ("Prob.", 100.0),
                ("Close Date", 160.0),
            ],
            Vec::new(),
        );
        if let Some(col) = table_view.table.column_mut(4) {
            col.align = Align::Right;
        }
        if let Some(col) = table_view.table.column_mut(5) {
            col.align = Align::Right;
        }
        // The HIDL table is the last child of its stack. Retain the authored slot and
        // attach a styled TableView so row selection and context actions share the same data.
        let old = controls.pipeline_table;
        let stack = self.ui.parent(old).expect("table stack");
        let style = self.ui.style(old).expect("table style").clone();
        assert!(self.ui.remove(old));
        let table = self.ui.add_child(stack, table_view);
        self.ui.set_style(table, style);
        self.ui.set_name(table, "pipeline_table");
        controls.pipeline_table = table;
        let mut tab_view = TabStripView::new(TabStrip::new(
            [
                ("Executive Overview", "dashboard"),
                ("Pipeline Deals", "table"),
                ("Regional Targets", "globe"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (label, icon))| {
                TabItem::new(format!("tab-{i}"), label)
                    .with_icon(icon)
                    .with_closable(false)
            })
            .collect(),
        ));
        tab_view.strip.set_active(0);
        *self
            .ui
            .get_mut::<TabStripView>(controls.tabs)
            .expect("tabs") = tab_view;
        // Match C# Revenue Channel Mix: keep content top-aligned inside the card
        // even when Regional Targets expands mid_h, and center the heading and labels.
        if let Some(st) = self.ui.style_mut(controls.mix_stack) {
            st.anchor = Origin::TopLeft;
            st.pivot = Some(Origin::TopLeft);
        }
        set_label_align(&mut self.ui, controls.mix_title, Origin::Top);
        for id in controls.channel_labels {
            set_label_align(&mut self.ui, id, Origin::Top);
        }
        self.ui
            .get_mut::<Selector>(controls.region_sel)
            .expect("region_sel")
            .set_index(0);
        let mut status_bar_widget = StatusBar::new();
        let backdrop_slot = status_bar_widget.add("Backdrop: Negotiating...", false);
        let region_slot = status_bar_widget.add("Region: Global", false);
        let feed_slot = status_bar_widget.add("Live Feed: Paused", true);
        self.status = StatusSlots {
            backdrop: backdrop_slot,
            region: region_slot,
            feed: feed_slot,
        };
        *self
            .ui
            .get_mut::<StatusBar>(controls.status_bar)
            .expect("status_bar") = status_bar_widget;
        let graph = self
            .ui
            .get_mut::<Graph>(controls.monthly_graph)
            .expect("monthly_graph");
        graph.set_bars(12);
        graph.count = 12;
        graph.unit = "K".into();
        graph.boxed = true;
        for (id, (_, share, color)) in controls.channel_meters.into_iter().zip(CHANNEL_SHARES) {
            let meter = self.ui.get_mut::<Meter>(id).expect("channel meter");
            meter.value = share;
            meter.color = Some(color);
        }
        self.controls = Some(controls);
        self.apply_backdrop_and_surfaces();
        self.refresh_all();
    }

    fn sync_backdrop(&mut self, c: &SceneContext<'_>) {
        use horizon::desktop::{BackdropKind as Host, DesktopCommandQueue, DesktopSnapshot};
        let request = if self.ui.appearance().reduce_transparency {
            Host::None
        } else {
            self.requested_backdrop.host()
        };
        let is_light = self.active_theme.is_light();
        let clean_acrylic = self.active_theme == ThemeKind::AeroGlass;
        let submission = (request, clean_acrylic, is_light);
        if self.submitted_backdrop != Some(submission)
            && let Some(queue) = c.resources.get::<DesktopCommandQueue>()
        {
            let tint = if is_light {
                Color::rgba(0.94, 0.96, 0.99, 0.44)
            } else {
                Color::rgba(0.07, 0.09, 0.13, 0.46)
            };
            queue.set_prefer_sdr_backdrop(true);
            queue.set_clean_acrylic(clean_acrylic);
            queue.set_acrylic_tint(Some(tint));
            queue.request_backdrop(request);
            self.submitted_backdrop = Some(submission);
        }
        let active = request != Host::None
            && c.resources
                .get::<DesktopSnapshot>()
                .is_some_and(|snapshot| snapshot.backdrop_active);
        if self.active_backdrop != active {
            self.active_backdrop = active;
            self.apply_backdrop_and_surfaces();
        }
    }

    fn apply_backdrop_and_surfaces(&mut self) {
        let reduce = self.ui.appearance().reduce_transparency;
        self.last_reduce_transparency = reduce;
        let palette = build_palette(self.active_theme, self.requested_backdrop, reduce);
        self.ui.set_skin(Some(theme::flat_skin(self.active_theme)));
        self.ui.set_theme(palette.theme);

        let c = self.c();
        let toolbar_card = c.toolbar_card;
        let kpi_cards = c.kpi_cards;
        let revenue_chart_card = c.revenue_chart_card;
        let channel_mix_card = c.channel_mix_card;
        let pipeline_card = c.pipeline_card;
        let pipeline_table = c.pipeline_table;
        let status_bar = c.status_bar;
        let menu_bar = c.menu_bar;
        let backdrop_sel = c.backdrop_sel;
        let theme_sel = c.theme_sel;

        if let Some(p) = self.ui.get_mut::<Panel>(toolbar_card) {
            p.color = Some(palette.toolbar_bg);
            p.outline = Some(palette.border);
        }
        for card in kpi_cards {
            if let Some(p) = self.ui.get_mut::<Panel>(card) {
                p.color = Some(palette.card_bg);
                p.outline = Some(palette.border);
            }
        }
        for card in [revenue_chart_card, channel_mix_card, pipeline_card] {
            if let Some(p) = self.ui.get_mut::<Panel>(card) {
                p.color = Some(palette.card_bg);
                p.outline = Some(palette.border);
            }
        }

        let make_glass = |tint: Color, radius: f32| -> Option<GlassParams> {
            if reduce || !self.requested_backdrop.is_translucent() {
                return None;
            }
            let base = match self.requested_backdrop {
                BackdropKind::Acrylic => GlassParams::acrylic(Rect::ZERO),
                BackdropKind::Mica | BackdropKind::MicaAlt => {
                    GlassParams::frosted(Rect::ZERO).clean()
                }
                BackdropKind::Solid => return None,
            };
            Some(base.with_radius(radius).with_tint(tint))
        };
        self.ui
            .set_glass(toolbar_card, make_glass(palette.toolbar_bg, 8.0));
        for card in kpi_cards {
            self.ui.set_glass(card, make_glass(palette.card_bg, 10.0));
        }
        for card in [revenue_chart_card, channel_mix_card, pipeline_card] {
            self.ui.set_glass(card, make_glass(palette.card_bg, 10.0));
        }
        self.ui.set_popup_glass(make_glass(palette.card_bg, 10.0));

        let theme = self.ui.theme;
        if let Some(tv) = self.ui.get_mut::<TableView>(pipeline_table) {
            let won = theme.success;
            let commit = theme.info();
            let muted = theme.readable_muted();
            tv.set_cell_style(Some(CellStyler::new(move |row, col| {
                if col == 2 {
                    match row.get(2).map(String::as_str) {
                        Some("Closed-Won") => CellStyle::colored(won),
                        Some("Commit") => CellStyle::colored(commit),
                        Some("Discovery") => CellStyle::colored(muted),
                        _ => CellStyle::default(),
                    }
                } else {
                    CellStyle::default()
                }
            })));
        }

        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            let bd_text = if reduce && self.requested_backdrop.is_translucent() {
                format!(
                    "$(sparkle) Backdrop: {} (Reduced Transparency)",
                    self.requested_backdrop.label()
                )
            } else if self.requested_backdrop == BackdropKind::Solid && !self.active_backdrop {
                "Backdrop: None (Off)".to_owned()
            } else if self.requested_backdrop.is_translucent() {
                format!(
                    "$(sparkle) Backdrop: {} ({})",
                    self.requested_backdrop.label(),
                    if self.active_backdrop {
                        "Desktop"
                    } else {
                        self.requested_backdrop.state_label()
                    }
                )
            } else {
                format!(
                    "Backdrop: {} ({})",
                    self.requested_backdrop.label(),
                    if self.active_backdrop {
                        "Desktop"
                    } else {
                        self.requested_backdrop.state_label()
                    }
                )
            };
            bar.set_text(self.status.backdrop, bd_text);
        }

        if let Some(dd) = self.ui.get_mut::<Selector>(backdrop_sel) {
            if let Some(idx) = BackdropKind::ALL
                .iter()
                .position(|b| *b == self.requested_backdrop)
            {
                dd.set_index(idx);
            }
        }
        if let Some(dd) = self.ui.get_mut::<Selector>(theme_sel) {
            if let Some(idx) = ThemeKind::ALL.iter().position(|t| *t == self.active_theme) {
                dd.set_index(idx);
            }
        }

        if let Some(menu) = self.ui.get_mut::<MenuBar>(menu_bar) {
            if let Some(bd_menu) = menu.menu_mut(1) {
                for (i, item) in bd_menu.items.iter_mut().enumerate() {
                    item.checked = BackdropKind::ALL
                        .get(i)
                        .is_some_and(|b| *b == self.requested_backdrop);
                }
            }
            if let Some(th_menu) = menu.menu_mut(2) {
                for (i, item) in th_menu.items.iter_mut().enumerate() {
                    item.checked = ThemeKind::ALL
                        .get(i)
                        .is_some_and(|t| *t == self.active_theme);
                }
            }
        }
    }

    fn fit_layout(&mut self, viewport: Rect) {
        let size = viewport.size();
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        if !self.layout_dirty && (size - self.last_viewport).length_squared() < 0.25 {
            return;
        }
        self.last_viewport = size;
        self.layout_dirty = false;

        let c = self.c();
        let body = c.body;
        let kpi_row = c.kpi_row;
        let kpi_cards = c.kpi_cards;
        let quota_prog = c.quota_prog;
        let win_meter = c.win_meter;
        let mid_row = c.mid_row;
        let revenue_chart_card = c.revenue_chart_card;
        let monthly_graph = c.monthly_graph;
        let channel_mix_card = c.channel_mix_card;
        let channel_seg = c.channel_seg;
        let channel_meters = c.channel_meters;
        let pipeline_card = c.pipeline_card;
        let pipeline_table = c.pipeline_table;

        let body_h = (size.y - TITLE_BAR_H - STATUS_BAR_H).max(300.0);
        if let Some(st) = self.ui.style_mut(body) {
            st.size = vec2(size.x, body_h);
        }

        let inner_w = (size.x - 32.0).max(520.0);
        let inner_h = (body_h - 20.0).max(280.0);

        let show_kpi = self.active_tab != 1;
        let show_mid = self.active_tab != 1;
        let show_pipe = self.active_tab != 2;

        self.ui.set_visible(kpi_row, show_kpi);
        self.ui.set_visible(mid_row, show_mid);
        self.ui.set_visible(pipeline_card, show_pipe);

        let kpi_h = 108.0;
        let kpi_w = ((inner_w - 36.0) / 4.0).max(120.0);
        if let Some(st) = self.ui.style_mut(kpi_row) {
            st.size = vec2(inner_w, kpi_h);
        }
        for card in kpi_cards {
            if let Some(st) = self.ui.style_mut(card) {
                st.size = vec2(kpi_w, kpi_h);
            }
        }
        for w in [quota_prog, win_meter] {
            if let Some(st) = self.ui.style_mut(w) {
                st.size.x = (kpi_w - 28.0).max(80.0);
            }
        }

        let mid_h = if self.active_tab == 2 {
            (inner_h - kpi_h - 128.0).max(220.0)
        } else {
            196.0
        };
        let chart_w = (inner_w * 0.61).max(260.0);
        let mix_w = (inner_w - chart_w - 12.0).max(220.0);

        if let Some(st) = self.ui.style_mut(mid_row) {
            st.size = vec2(inner_w, mid_h);
        }
        if let Some(st) = self.ui.style_mut(revenue_chart_card) {
            st.size = vec2(chart_w, mid_h);
        }
        if let Some(st) = self.ui.style_mut(monthly_graph) {
            st.size = vec2((chart_w - 28.0).max(120.0), (mid_h - 60.0).max(96.0));
        }
        if let Some(st) = self.ui.style_mut(channel_mix_card) {
            st.size = vec2(mix_w, mid_h);
        }
        if let Some(st) = self.ui.style_mut(channel_seg) {
            st.size.x = (mix_w - 28.0).max(120.0);
        }
        for m in channel_meters {
            if let Some(st) = self.ui.style_mut(m) {
                st.size = vec2((mix_w - 28.0).max(120.0), 8.0);
            }
        }

        let used_vertical = 32.0
            + 48.0
            + 24.0
            + if show_kpi { kpi_h + 12.0 } else { 0.0 }
            + if show_mid { mid_h + 12.0 } else { 0.0 };
        let pipe_h = (inner_h - used_vertical).max(180.0);
        if let Some(st) = self.ui.style_mut(pipeline_card) {
            st.size = vec2(inner_w, pipe_h);
        }
        // Keep the intrinsic size in sync with the resized card. Its stack
        // has 14 px insets, a 30 px search row and 8 px vertical spacing.
        let extent = vec2(inner_w - 28., pipe_h - 66.);
        self.ui.style_mut(pipeline_table).expect("pipeline").size = extent;
        if let Some(tv) = self.ui.get_mut::<TableView>(pipeline_table) {
            let table_w = (inner_w - 40.0).max(320.0);
            let scale = table_w / 1230.0;
            let base = [310.0, 170.0, 160.0, 180.0, 150.0, 100.0, 160.0];
            for (i, w) in base.iter().enumerate() {
                if let Some(col) = tv.table.column_mut(i) {
                    col.width = (w * scale).max(64.0);
                }
            }
            let body_height = (extent.y - tv.header_height()).max(0.);
            tv.table.set_viewport_height(body_height);
        }
    }

    fn refresh_all(&mut self) {
        let m = self.data.metrics();
        let c = self.c();
        let arr_val = c.arr_val;
        let book_val = c.book_val;
        let quota_prog = c.quota_prog;
        let win_val = c.win_val;
        let win_meter = c.win_meter;
        let cycle_val = c.cycle_val;
        let monthly_graph = c.monthly_graph;
        let channel_seg = c.channel_seg;
        let status_bar = c.status_bar;

        if let Some(ro) = self.ui.get_mut::<Readout>(arr_val) {
            ro.value = format!("${:.2}M", m.arr_millions);
        }
        if let Some(ro) = self.ui.get_mut::<Readout>(book_val) {
            ro.value = format!("${:.2}M", m.bookings_millions);
        }
        if let Some(pb) = self.ui.get_mut::<ProgressBar>(quota_prog) {
            pb.value = m.quota_progress;
        }
        if let Some(ro) = self.ui.get_mut::<Readout>(win_val) {
            ro.value = format!("{:.1}", m.win_rate_pct);
        }
        if let Some(wm) = self.ui.get_mut::<Meter>(win_meter) {
            wm.value = m.win_rate_ratio;
        }
        if let Some(ro) = self.ui.get_mut::<Readout>(cycle_val) {
            ro.value = format!("{:.1}", m.cycle_days);
        }
        if let Some(g) = self.ui.get_mut::<Graph>(monthly_graph) {
            for i in 0..12 {
                g.set(i, m.monthly_values[i], m.monthly_peaks[i]);
            }
            g.top = m.monthly_top;
            g.line = m.monthly_line;
            g.budget = m.monthly_line;
        }
        if let Some(seg) = self.ui.get_mut::<SegmentBar>(channel_seg) {
            seg.clear();
            seg.whole = 100.0;
            for (_, share, color) in CHANNEL_SHARES {
                seg.add(share * 100.0, color, None);
            }
        }
        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            bar.set_text(
                self.status.region,
                format!("Region: {}", self.data.active_region),
            );
        }
        self.rebuild_pipeline_table();
    }

    fn rebuild_pipeline_table(&mut self) {
        self.last_table_click = None;
        let filtered = self.data.filtered_deals();
        self.visible_deal_indices = filtered.iter().map(|(idx, _)| *idx).collect();
        let rows: Vec<Vec<String>> = filtered.into_iter().map(|(_, d)| d.to_row()).collect();
        let table_id = self.c().pipeline_table;
        if let Some(tv) = self.ui.get_mut::<TableView>(table_id) {
            tv.replace_rows(rows);
        }
    }

    fn notify(&mut self, text: impl Into<String>, icon: &str, tone: Tone) {
        let feed_id = self.c().notifications;
        if let Some(feed) = self.ui.get_mut::<NotificationFeed>(feed_id) {
            feed.show(text, icon, tone, 4.0, Vec::new());
        }
    }

    fn inspect_deal(&mut self, source_row: usize) {
        let Some(&deal_idx) = self.visible_deal_indices.get(source_row) else {
            return;
        };
        let Some(d) = self.data.deals.get(deal_idx).cloned() else {
            return;
        };
        let body = format!(
            "Region: {}\nStage: {}\nOwner: {}\nACV: {}\nProbability: {}%\nTarget Close: {}",
            d.region,
            d.stage,
            d.owner,
            format_dollars(d.acv_dollars),
            d.probability,
            d.close_date
        );
        let dialog_id = self.c().inspect_dialog;
        if let Some(dlg) = self.ui.get_mut::<Dialog>(dialog_id) {
            *dlg = Dialog::info(d.account, body);
        }
        self.ui.set_visible(dialog_id, true);
        self.ui.set_modal(dialog_id, true);
    }

    fn show_deal_context_popup(&mut self, source_row: usize, at: Vec2) {
        let Some(&deal_idx) = self.visible_deal_indices.get(source_row) else {
            return;
        };
        let Some(d) = self.data.deals.get(deal_idx).cloned() else {
            return;
        };
        self.context_account = Some(d.account.clone());
        let dialog_id = self.c().context_dialog;
        if let Some(dlg) = self.ui.get_mut::<Dialog>(dialog_id) {
            let mut popup = Dialog::popup(
                d.account,
                format!("{}  •  {}", d.stage, format_dollars(d.acv_dollars)),
                vec![
                    DialogChoice::new("Inspect Deal"),
                    DialogChoice::new("Mark Closed-Won"),
                    DialogChoice::new("Close"),
                ],
            );
            popup.place_at(at, 20.0);
            *dlg = popup;
        }
        self.ui.set_visible(dialog_id, true);
        self.ui.set_modal(dialog_id, true);
    }

    fn mark_closed_won(&mut self, deal_idx: usize) {
        let Some(deal) = self.data.deals.get_mut(deal_idx) else {
            return;
        };
        deal.stage = "Closed-Won".to_owned();
        deal.probability = 100;
        let msg = format!(
            "Closed-Won: {} ({})",
            deal.account,
            format_dollars(deal.acv_dollars)
        );
        self.refresh_all();
        self.notify(msg, "check", Tone::Success);
    }

    fn set_backdrop(&mut self, backdrop: BackdropKind) {
        self.requested_backdrop = backdrop;
        self.apply_backdrop_and_surfaces();
    }

    fn set_theme(&mut self, theme: ThemeKind) {
        self.active_theme = theme;
        self.apply_backdrop_and_surfaces();
    }

    fn handle_command(&mut self, cmd: u64, commands: &mut horizon::SceneCommands) {
        match cmd {
            CMD_REFRESH => {
                self.refresh_all();
                self.notify("Metrics recalculated.", "sync", Tone::Info);
            }
            CMD_QUIT => commands.exit(),
            other
                if (CMD_BACKDROP_BASE..CMD_BACKDROP_BASE + BackdropKind::ALL.len() as u64)
                    .contains(&other) =>
            {
                let idx = (other - CMD_BACKDROP_BASE) as usize;
                if let Some(bd) = BackdropKind::ALL.get(idx).copied() {
                    self.set_backdrop(bd);
                }
            }
            other
                if (CMD_THEME_BASE..CMD_THEME_BASE + ThemeKind::ALL.len() as u64)
                    .contains(&other) =>
            {
                let idx = (other - CMD_THEME_BASE) as usize;
                if let Some(tk) = ThemeKind::ALL.get(idx).copied() {
                    self.set_theme(tk);
                }
            }
            _ => {}
        }
    }

    fn handle_action(
        &mut self,
        source: WidgetId,
        action: Action,
        primary_press: Option<f64>,
        commands: &mut horizon::SceneCommands,
    ) {
        let c = self.c();
        let title_bar = c.title_bar;
        let tabs = c.tabs;
        let region_sel = c.region_sel;
        let backdrop_sel = c.backdrop_sel;
        let theme_sel = c.theme_sel;
        let live_toggle = c.live_toggle;
        let search_box = c.search_box;
        let pipeline_table = c.pipeline_table;
        let inspect_dialog = c.inspect_dialog;
        let context_dialog = c.context_dialog;
        let status_bar = c.status_bar;

        match action {
            Action::Command(cmd) => self.handle_command(cmd, commands),
            Action::Custom(ref tag) if source == title_bar => match tag.as_str() {
                window_action::DRAG => commands.drag_window(),
                window_action::MINIMIZE => commands.set_minimized(true),
                window_action::MAXIMIZE => {
                    self.maximized = true;
                    commands.set_maximized(true);
                }
                window_action::RESTORE => {
                    self.maximized = false;
                    commands.set_maximized(false);
                }
                window_action::CLOSE => commands.exit(),
                _ => {}
            },
            Action::Selected(idx) if source == tabs => {
                self.active_tab = idx;
                self.layout_dirty = true;
                let (title, icon) = match idx {
                    1 => ("Pipeline Deals", "table"),
                    2 => ("Regional Targets", "globe"),
                    _ => ("Executive Overview", "dashboard"),
                };
                self.notify(format!("Switched to {title}"), icon, Tone::Info);
            }
            Action::Selected(idx) if source == region_sel => {
                if let Some(region) = REGIONS.get(idx) {
                    self.data.active_region = (*region).to_owned();
                    self.refresh_all();
                }
            }
            Action::Selected(idx) if source == backdrop_sel => {
                if let Some(bd) = BackdropKind::ALL.get(idx).copied() {
                    self.set_backdrop(bd);
                }
            }
            Action::Selected(idx) if source == theme_sel => {
                if let Some(tk) = ThemeKind::ALL.get(idx).copied() {
                    self.set_theme(tk);
                }
            }
            Action::Changed if source == live_toggle => {
                let on = self.ui.get::<Toggle>(live_toggle).is_some_and(|t| t.on);
                self.live_feed_on = on;
                self.live_feed_timer = 0.0;
                if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
                    bar.set_text(
                        self.status.feed,
                        if on {
                            "$(pulse) Live Feed: Active (2s)"
                        } else {
                            "Live Feed: Paused"
                        },
                    );
                }
                if on {
                    commands.request_redraw_after(Duration::from_secs_f32(LIVE_FEED_INTERVAL));
                }
            }
            Action::Changed if source == search_box => {
                if let Some(tb) = self.ui.get::<TextBox>(search_box) {
                    self.data.search_query = tb.text().to_owned();
                }
                self.rebuild_pipeline_table();
            }
            Action::Selected(row) if source == pipeline_table => {
                // Keyboard and secondary-button selections are not double-clicks.
                let Some(time) = primary_press else {
                    self.last_table_click = None;
                    return;
                };
                let is_double = self
                    .last_table_click
                    .is_some_and(|(prev, t)| prev == row && (time - t) <= DOUBLE_CLICK_SECS);
                self.last_table_click = Some((row, time));
                if is_double {
                    self.last_table_click = None;
                    self.inspect_deal(row);
                }
            }
            Action::Submitted(_) if source == pipeline_table => {
                let current = self
                    .ui
                    .get::<TableView>(pipeline_table)
                    .and_then(|tv| tv.table.current_row());
                if let Some(row) = current {
                    self.inspect_deal(row);
                }
            }
            _ if source == inspect_dialog => {
                let closed = self
                    .ui
                    .get::<Dialog>(inspect_dialog)
                    .is_some_and(|d| !d.is_open());
                if closed {
                    self.ui.set_visible(inspect_dialog, false);
                    self.ui.set_modal(inspect_dialog, false);
                }
            }
            _ if source == context_dialog => {
                let outcome = self
                    .ui
                    .get::<Dialog>(context_dialog)
                    .and_then(|d| (!d.is_open()).then(|| d.outcome().cloned()).flatten());
                if let Some(out) = outcome {
                    self.ui.set_visible(context_dialog, false);
                    self.ui.set_modal(context_dialog, false);
                    if let DialogOutcome::Choice { index, .. } = out {
                        if let Some(deal_idx) = self.context_account.take().and_then(|id| {
                            self.data.deals.iter().position(|item| item.account == id)
                        }) {
                            if index == 0 {
                                if let Some(vis) = self
                                    .visible_deal_indices
                                    .iter()
                                    .position(|&i| i == deal_idx)
                                {
                                    self.inspect_deal(vis);
                                }
                            } else if index == 1 {
                                self.mark_closed_won(deal_idx);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn sync_modal_dialogs(&mut self) {
        let c = self.c();
        let context_dialog = c.context_dialog;
        for dialog_id in [c.inspect_dialog, context_dialog] {
            if self.ui.is_visible(dialog_id)
                && self
                    .ui
                    .get::<Dialog>(dialog_id)
                    .is_some_and(|d| !d.is_open())
            {
                self.ui.set_visible(dialog_id, false);
                self.ui.set_modal(dialog_id, false);
                if dialog_id == context_dialog {
                    self.context_account = None;
                }
            }
        }
    }

    fn handle_right_click_table(&mut self, input: &InputState) {
        // Movements may follow a press before the next update. Anchor the
        // popup to the press event, never the pointer's end-of-frame position.
        let Some(at) = input.events().iter().find_map(|event| match &event.event {
            InputEvent::Pointer(p)
                if p.phase == horizon::input::Phase::Down && p.button == MouseButton::Right =>
            {
                Some(p.position)
            }
            _ => None,
        }) else {
            return;
        };
        let table_id = self.c().pipeline_table;
        let Some(bounds) = self.ui.bounds(table_id) else {
            return;
        };
        // Respect modal/popup hit ownership. The view resolves the actual header,
        // themed row height, scroll, filter and column sort to a source index.
        if self.ui.hit_test(at) != Some(table_id) {
            return;
        }
        if let Some(row) = self
            .ui
            .get::<TableView>(table_id)
            .and_then(|tv| tv.source_row_at(bounds, at))
        {
            self.show_deal_context_popup(row, at);
        }
    }
}

impl Scene for DashboardScene {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        self.build_ui();
        self.fit_layout(c.viewport);
    }

    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        if self.ui.appearance().reduce_transparency != self.last_reduce_transparency {
            self.apply_backdrop_and_surfaces();
        }
        self.sync_backdrop(c);
        self.fit_layout(c.viewport);
        c.update_ui(&mut self.ui, dt);

        let actions: Vec<_> = self.ui.drain_actions().collect();
        #[cfg(not(target_arch = "wasm32"))]
        desktop_trace::report(&self.ui, c.input, &actions);
        let primary_press = c
            .input
            .events()
            .iter()
            .any(|event| {
                matches!(&event.event, InputEvent::Pointer(p)
                if p.phase == horizon::input::Phase::Down && p.button == MouseButton::Left)
            })
            .then_some(c.time);
        for (source, action) in actions {
            self.handle_action(source, action, primary_press, c.commands);
        }
        self.sync_modal_dialogs();

        self.handle_right_click_table(c.input);

        if c.input.pressed(Key::R) && c.input.modifiers.primary() {
            self.handle_command(CMD_REFRESH, c.commands);
        }
        if c.input.pressed(Key::F4) && c.input.modifiers.alt {
            self.handle_command(CMD_QUIT, c.commands);
        }

        if self.live_feed_on {
            self.live_feed_timer += dt.max(0.0);
            if self.live_feed_timer >= LIVE_FEED_INTERVAL {
                self.live_feed_timer = 0.0;
                let incoming = self.data.spawn_incoming_deal();
                let msg = format!(
                    "New Commit: {} ({})",
                    incoming.account,
                    format_dollars(incoming.acv_dollars)
                );
                self.refresh_all();
                self.notify(msg, "sparkle", Tone::Accent);
            }
            c.commands.request_redraw_after(Duration::from_secs_f32(
                (LIVE_FEED_INTERVAL - self.live_feed_timer).max(0.05),
            ));
        }
    }

    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        let reduce = self.ui.appearance().reduce_transparency;
        let palette = build_palette(self.active_theme, self.requested_backdrop, reduce);
        f.clear_color = if self.active_backdrop && !reduce {
            let base = palette.clear_color;
            let alpha = if self.requested_backdrop == BackdropKind::Acrylic {
                0.14
            } else {
                0.
            };
            Color::rgba(base.r * alpha, base.g * alpha, base.b * alpha, alpha)
        } else {
            palette.clear_color
        };
        if !reduce && !self.active_backdrop {
            paint_backdrop_canvas(
                &mut f.canvas,
                c.viewport,
                self.requested_backdrop,
                self.active_theme,
                c.runtime as f32,
            );
        }
        f.draw_ui(&mut self.ui);
    }
}

/// Converts a C# `font.size * text_scale` pixel height into Rust em pixels
/// using the active skin's default font size and `horizon::ui::theme::authored_height_to_em`.
fn skin_text_em(ui: &Ui, scale: f32) -> f32 {
    if let Some(size) = ui
        .skin()
        .and_then(|pack| {
            pack.fonts
                .iter()
                .find(|f| f.role == "default")
                .and_then(|f| f.size)
        })
        .filter(|n| *n > 0)
    {
        return horizon::ui::theme::authored_height_to_em(f32::from(size) * scale, &ui.font);
    }
    scale * 14.0 / 0.4
}

/// Aligns a layout-loaded label (bare or wrapped by `LayoutStyled`).
fn set_label_align(ui: &mut Ui, id: WidgetId, align: Origin) {
    if let Some(label) = ui.get_mut::<Label>(id) {
        label.align = align;
    } else if let Some(styled) = ui.get_mut::<horizon::ui::layout_script::LayoutStyled<Label>>(id) {
        styled.inner.align = align;
    }
}

fn parse_args() -> (ThemeKind, BackdropKind) {
    let mut theme = ThemeKind::AcrylicSlate;
    let mut backdrop = BackdropKind::Acrylic;
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--theme" if i + 1 < args.len() => {
                theme = ThemeKind::parse(&args[i + 1]);
                i += 2;
            }
            arg if arg.starts_with("--theme=") => {
                theme = ThemeKind::parse(&arg["--theme=".len()..]);
                i += 1;
            }
            "--backdrop" if i + 1 < args.len() => {
                backdrop = BackdropKind::parse(&args[i + 1]);
                i += 2;
            }
            arg if arg.starts_with("--backdrop=") => {
                backdrop = BackdropKind::parse(&arg["--backdrop=".len()..]);
                i += 1;
            }
            _ => i += 1,
        }
    }
    (theme, backdrop)
}

fn main() -> Result<(), horizon::RunError> {
    let (theme, backdrop) = parse_args();
    let mut config = EngineConfig::new("Northstar Revenue Ops", 1440, 900).application();
    config.window.decorations = false;
    config.window.resizable = true;
    config.window.vsync = true;
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".into());
    }
    config.clear_color = build_palette(theme, backdrop, false).clear_color;
    let engine = GameEngine::new(config);
    #[cfg(not(target_arch = "wasm32"))]
    let engine = engine
        .with_capture(horizon::CaptureOptions::from_env().with_args(std::env::args().skip(1)));
    let mut engine = engine;
    engine.desktop.custom_frame = true;
    engine.desktop.scale_to_display = true;
    engine.desktop.prefer_sdr_backdrop = true;
    engine.desktop.backdrop = backdrop.host();
    let result = engine.run(DashboardScene::new(theme, backdrop));
    #[cfg(target_arch = "wasm32")]
    if let Err(ref err) = result {
        web_sys::console::error_1(&format!("SalesDashboard failed: {err}").into());
    }
    result
}

#[cfg(test)]
mod live_table_tests {
    use super::*;

    fn scene(engine: &GameEngine) -> &DashboardScene {
        engine.scenes.active::<DashboardScene>().unwrap()
    }

    fn click(engine: &mut GameEngine, target: WidgetId, at: Vec2) {
        engine.push_input(InputEvent::moved(at));
        engine.tick(0.016);
        let ui = &scene(engine).ui;
        let hit = ui.hit_test(at);
        assert_eq!(
            hit,
            Some(target),
            "point {at:?} hit {:?}, wanted {:?} at {:?}",
            hit.and_then(|id| ui.name(id)),
            ui.name(target),
            ui.bounds(target)
        );
        for down in [true, false] {
            engine.push_input(InputEvent::mouse(MouseButton::Left, down, at));
            engine.tick(0.016);
        }
    }

    fn inside(ui: &Ui, card: WidgetId, control: WidgetId) {
        let outer = ui.bounds(card).unwrap();
        let inner = ui.bounds(control).unwrap();
        assert!(
            inner.width > 0.
                && inner.height > 0.
                && inner.x >= outer.x
                && inner.y >= outer.y
                && inner.right() <= outer.right()
                && inner.bottom() <= outer.bottom(),
            "{:?} {inner:?} must fit {outer:?}",
            ui.name(control)
        );
    }

    #[test]
    fn live_resize_filter_select_and_open() {
        let mut engine =
            GameEngine::new(EngineConfig::new("Desktop workflow", 1440, 900).application());
        engine.resize([1440, 900], 1.);
        engine.start(DashboardScene::new(
            ThemeKind::default(),
            BackdropKind::Solid,
        ));
        engine.tick(0.016);
        let c = scene(&engine).c();
        let (table, card, dialog) = (c.pipeline_table, c.pipeline_card, c.inspect_dialog);

        let search = scene(&engine).c().search_box;
        for size in [[1100, 700], [1440, 900], [1100, 700]] {
            engine.resize(size, 1.);
            engine.tick(0.016);
            let ui = &scene(&engine).ui;
            inside(ui, card, table);
            inside(ui, card, search);
        }
        let p = scene(&engine).ui.bounds(search).unwrap().center();
        click(&mut engine, search, p);
        assert_eq!(scene(&engine).ui.focused(), Some(search));
        engine.push_input(InputEvent::Text("kestrel".to_owned()));
        engine.tick(0.016);
        let app = scene(&engine);
        assert_eq!(app.data.search_query, "kestrel");
        assert_eq!(app.visible_deal_indices.len(), 1);
        let view = app.ui.get::<TableView>(table).unwrap();
        let source = view.table.visible_row(0).unwrap();
        assert_eq!(view.table.rows().len(), 1);
        assert_eq!(view.table.rows()[source][0], "Kestrel BioLabs");
        assert_eq!(
            app.data.deals[app.visible_deal_indices[source]].account,
            "Kestrel BioLabs"
        );
        let bounds = app.ui.bounds(table).unwrap();

        let at = vec2(
            bounds.x + 50.,
            bounds.y + view.header_height() + view.table.row_height() * 0.5,
        );
        assert_eq!(view.source_row_at(bounds, at), Some(source));
        click(&mut engine, table, at);
        assert_eq!(
            scene(&engine)
                .ui
                .get::<TableView>(table)
                .unwrap()
                .table
                .current_row(),
            Some(source)
        );
        for down in [true, false] {
            engine.push_input(InputEvent::key(Key::Enter, down));
            engine.tick(0.016);
        }
        let ui = &scene(&engine).ui;
        assert!(
            ui.is_visible(dialog)
                && ui.is_modal(dialog)
                && ui.get::<Dialog>(dialog).unwrap().is_open()
        );
        engine.push_input(InputEvent::key(Key::Escape, true));
        engine.tick(0.016);
        assert!(!scene(&engine).ui.is_visible(dialog));
        engine.push_input(InputEvent::key(Key::Escape, false));
        engine.tick(0.016);
        // The later move leaves the table before the same frame is dispatched.
        engine.push_input(InputEvent::mouse(MouseButton::Right, true, at));
        engine.push_input(InputEvent::moved(vec2(5., 5.)));
        engine.tick(0.016);
        let app = scene(&engine);
        assert_eq!(app.context_account.as_deref(), Some("Kestrel BioLabs"));
        assert!(app.ui.is_modal(app.c().context_dialog));
    }

    #[test]
    fn sorted_filtered_scrolled_popup_survives_insert() {
        let mut app = DashboardScene::new(ThemeKind::default(), BackdropKind::Solid);
        app.build_ui();
        app.data.active_region = "North America".into();
        app.rebuild_pipeline_table();
        let table = app.c().pipeline_table;
        let (source, point) = {
            let view = app.ui.get_mut::<TableView>(table).unwrap();
            assert!(view.sort_column(4, None));
            let height = view.table.row_height();
            view.table.set_viewport_height(2. * height);
            view.table.set_scroll_y(height);
            let bounds = Rect::new(30., 50., 1400., view.header_height() + 2. * height);
            let point = vec2(75., bounds.y + view.header_height() + height * 0.5);
            let source = view
                .source_row_at(bounds, point)
                .expect("first displayed row");
            assert_eq!(view.table.rows()[source][0], "Vanguard Robotics");
            view.table.select_visible_row(1, Default::default());
            assert_eq!(view.table.current_row(), Some(source));
            (source, point)
        };
        app.show_deal_context_popup(source, point);
        assert_eq!(app.context_account.as_deref(), Some("Vanguard Robotics"));
        app.data.spawn_incoming_deal();
        app.rebuild_pipeline_table();
        let view = app.ui.get::<TableView>(table).unwrap();
        assert_eq!(view.table.sort_state().unwrap().column, 4);
        let source = view.table.current_row().unwrap();
        assert!(view.table.is_selected(source));
        assert_eq!(view.table.rows()[source][0], "Vanguard Robotics");
        assert_eq!(
            app.data.deals[app.visible_deal_indices[source]].account,
            app.context_account.unwrap()
        );
    }

    #[test]
    fn tabs_are_not_closable_channel_mix_is_centered_top_aligned_and_status_matches() {
        let mut engine =
            GameEngine::new(EngineConfig::new("Sales design", 1440, 900).application());
        engine.resize([1440, 900], 1.);
        engine.start(DashboardScene::new(
            ThemeKind::default(),
            BackdropKind::Solid,
        ));
        engine.tick(0.016);
        let app = scene(&engine);
        let c = app.c();
        let tab_view = app.ui.get::<TabStripView>(c.tabs).unwrap();
        assert_eq!(tab_view.strip.tabs().len(), 3);
        for tab in tab_view.strip.tabs() {
            assert!(!tab.closable, "tab {} must not show + close glyph", tab.label);
        }
        assert_eq!(
            app.ui.get::<StatusBar>(c.status_bar).unwrap().text(0),
            "Backdrop: None (Off)"
        );
        for id in std::iter::once(c.mix_title).chain(c.channel_labels) {
            let align = app
                .ui
                .get::<Label>(id)
                .map(|l| l.align)
                .or_else(|| {
                    app.ui
                        .get::<horizon::ui::layout_script::LayoutStyled<Label>>(id)
                        .map(|s| s.inner.align)
                })
                .expect("channel mix label");
            assert_eq!(align, Origin::Top);
        }
        for id in c.channel_meters {
            assert!((app.ui.bounds(id).unwrap().height - 8.0).abs() <= 0.5);
        }

        // Switch to Regional Targets (tall channel_mix_card) and verify top alignment.
        let mut cmds = horizon::SceneCommands::default();
        let tabs_id = c.tabs;
        engine
            .scenes
            .active_mut::<DashboardScene>()
            .unwrap()
            .handle_action(tabs_id, Action::Selected(2), None, &mut cmds);
        engine.tick(0.016);
        let app = scene(&engine);
        let card = app.ui.bounds(app.c().channel_mix_card).unwrap();
        let stack = app.ui.bounds(app.c().mix_stack).unwrap();
        assert!(
            stack.y - card.y <= 18.0,
            "mix_stack {stack:?} must stay top-aligned inside {card:?}"
        );
        let table = app.ui.get::<TableView>(app.c().pipeline_table).unwrap();
        assert_eq!(table.table.columns().len(), 7);
    }
}
