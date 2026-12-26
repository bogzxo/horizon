//! Native capture accepts `--quit-after <seconds>` through the shared application schedule.
//! Meridian Private Bank: the 2D Horizon.UI port of `samples/AcrylicBank`.
//!
//! Uses real `horizon-ui` controls, translucent acrylic/mica WebGPU canvas backdrop
//! fallback, overlay notifications, modal receipt & context popups, responsive
//! resize layout, and non-blocking simulated wire settlement.

#[path = "acrylic_bank/data.rs"]
mod data;
#[path = "acrylic_bank/theme.rs"]
mod theme;

#[cfg(not(target_arch = "wasm32"))]
#[path = "desktop_support/trace.rs"]
mod desktop_trace;

use data::{
    BankData, LedgerFilter, SettlementQueue, Waker, format_cents_plain, format_cents_whole,
    utc_hms, waker_for,
};
use horizon::WakeHandle;
use horizon::graphics::effects::GlassParams;

use horizon::prelude::*;
use horizon::ui::choices::{Align, CellStyle, Dropdown};
use horizon::ui::controls::{Button, NumericBox, ProgressBar, TextBox};
use horizon::ui::dialogs::{Dialog, DialogChoice, DialogOutcome};
use horizon::ui::display::{Badge, Graph, Readout, SegmentBar};
use horizon::ui::lists::{CellStyler, TableView, dropdown_strings};
use horizon::ui::menus::MenuBar;
use horizon::ui::panels::{Panel, StatusBar, window_action};
use horizon::ui::theme::Tone;
use horizon::ui::work_cards::NotificationFeed;
use horizon::ui::{Action, Ui, WidgetId};
use theme::{BackdropKind, ThemeKind, build_palette, paint_backdrop_canvas};

const BANK_LAYOUT: &str = include_str!("../../samples/AcrylicBank/Assets/ui/bank.layout.hor");

const TITLE_BAR_H: f32 = 38.0;
const STATUS_BAR_H: f32 = 26.0;
const DOUBLE_CLICK_SECS: f64 = 0.45;

const CMD_REFRESH: u64 = 1001;
const CMD_QUIT: u64 = 1002;
const CMD_BACKDROP_ACRYLIC: u64 = 2001;
const CMD_BACKDROP_MICA: u64 = 2002;
const CMD_BACKDROP_MICA_ALT: u64 = 2003;
const CMD_BACKDROP_SOLID: u64 = 2004;
const CMD_THEME_BASE: u64 = 3000;

struct Controls {
    title_bar: WidgetId,
    menu_bar: WidgetId,
    shell: WidgetId,
    sidebar: WidgetId,
    nav_buttons: [WidgetId; 5],
    btn_acrylic: WidgetId,
    btn_mica: WidgetId,
    btn_solid: WidgetId,
    kpi_cards: [WidgetId; 4],
    balance_val: WidgetId,
    vault_val: WidgetId,
    vault_prog: WidgetId,
    alloc_bar: WidgetId,
    spend_graph: WidgetId,
    ledger_card: WidgetId,
    filter_buttons: [WidgetId; 4],
    transactions_table: WidgetId,
    transfer_card: WidgetId,
    from_account: WidgetId,
    to_account: WidgetId,
    amount_box: WidgetId,
    memo_box: WidgetId,
    send_btn: WidgetId,
    notifications: WidgetId,
    status_bar: WidgetId,
    receipt_dialog: WidgetId,
    context_dialog: WidgetId,
}

struct StatusSlots {
    backdrop: usize,
    theme: usize,
    sync: usize,
}

struct BankScene {
    ui: Ui,
    controls: Option<Controls>,
    status: StatusSlots,
    data: BankData,
    settlements: SettlementQueue,
    waker: Option<Waker>,
    active_theme: ThemeKind,
    requested_backdrop: BackdropKind,
    last_reduce_transparency: bool,
    submitted_backdrop: Option<(horizon::desktop::BackdropKind, bool)>,
    active_backdrop: bool,
    last_viewport: Vec2,
    maximized: bool,
    visible_tx_indices: Vec<usize>,
    last_table_click: Option<(usize, f64)>,
    context_ref_code: Option<String>,
}

impl BankScene {
    fn new(theme: ThemeKind, backdrop: BackdropKind) -> Self {
        Self {
            ui: Ui::new(),
            controls: None,
            status: StatusSlots {
                backdrop: 0,
                theme: 1,
                sync: 2,
            },
            data: BankData::new(),
            settlements: SettlementQueue::default(),
            waker: None,
            active_theme: theme,
            requested_backdrop: backdrop,
            last_reduce_transparency: false,
            submitted_backdrop: None,
            active_backdrop: false,
            last_viewport: Vec2::ZERO,
            maximized: false,
            visible_tx_indices: Vec::new(),
            last_table_click: None,
            context_ref_code: None,
        }
    }

    fn c(&self) -> &Controls {
        self.controls.as_ref().expect("scene initialized")
    }

    fn load_scripted_controls(&mut self) -> Result<Controls, String> {
        let mut scripted = Ui::new();
        scripted.set_skin(Some(theme::flat_skin(self.active_theme)));
        scripted.load_layout(BANK_LAYOUT)?;
        let find = |ui: &Ui, name: &str| {
            ui.find(name)
                .ok_or_else(|| format!("Missing layout control {name}"))
        };
        let notifications = find(&scripted, "notifications")?;
        let status_bar = find(&scripted, "status_bar")?;
        let controls = Controls {
            title_bar: find(&scripted, "title_bar")?,
            menu_bar: find(&scripted, "menu_bar")?,
            shell: find(&scripted, "shell")?,
            sidebar: find(&scripted, "sidebar")?,
            nav_buttons: [
                find(&scripted, "nav_overview")?,
                find(&scripted, "nav_accounts")?,
                find(&scripted, "nav_vault")?,
                find(&scripted, "nav_transfers")?,
                find(&scripted, "nav_statements")?,
            ],
            btn_acrylic: find(&scripted, "btn_acrylic")?,
            btn_mica: find(&scripted, "btn_mica")?,
            btn_solid: find(&scripted, "btn_solid")?,
            kpi_cards: [
                find(&scripted, "balance_card")?,
                find(&scripted, "vault_card")?,
                find(&scripted, "alloc_card")?,
                find(&scripted, "pace_card")?,
            ],
            balance_val: find(&scripted, "balance_val")?,
            vault_val: find(&scripted, "vault_val")?,
            vault_prog: find(&scripted, "vault_prog")?,
            alloc_bar: find(&scripted, "alloc_bar")?,
            spend_graph: find(&scripted, "spend_graph")?,
            ledger_card: find(&scripted, "ledger_card")?,
            filter_buttons: [
                find(&scripted, "filter_all")?,
                find(&scripted, "filter_cred")?,
                find(&scripted, "filter_deb")?,
                find(&scripted, "filter_pend")?,
            ],
            transactions_table: find(&scripted, "transactions_table")?,
            transfer_card: find(&scripted, "transfer_card")?,
            from_account: find(&scripted, "from_account")?,
            to_account: find(&scripted, "to_account")?,
            amount_box: find(&scripted, "amount_box")?,
            memo_box: find(&scripted, "memo_box")?,
            send_btn: find(&scripted, "send_btn")?,
            notifications,
            status_bar,
            receipt_dialog: {
                let mut d = Dialog::info("Receipt", "");
                d.close();
                let id = scripted.add(d);
                scripted.set_visible(id, false);
                scripted.set_z(id, 60);
                id
            },
            context_dialog: {
                let mut d = Dialog::popup("Transaction", "", vec![DialogChoice::new("Close")]);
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
            (controls.balance_val, 0.25, "USD", 0.13),
            (controls.vault_val, 0.22, "/ $100k", 0.13),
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
        for (name, text, icon, tone) in [(
            "balance_badge",
            "+8.4% this month",
            "arrow-up",
            Tone::Success,
        )] {
            let id = find(&scripted, name)?;
            let badge = scripted
                .get_mut::<Badge>(id)
                .ok_or_else(|| format!("Invalid badge {name}"))?;
            badge.text = text.into();
            badge.icon = icon.into();
            badge.tone = tone;
        }
        scripted
            .get_mut::<ProgressBar>(controls.vault_prog)
            .ok_or("invalid progress bar")?
            .show_text = false;
        self.ui = scripted;
        Ok(controls)
    }

    fn build_ui(&mut self) {
        let mut controls = self
            .load_scripted_controls()
            .unwrap_or_else(|e| panic!("Failed to bind layout: {e}"));
        let mut menu_bar = MenuBar::new();
        let acc_idx = menu_bar.add_menu_title("Accounts");
        menu_bar.add_item_action(acc_idx, "Refresh Balances", CMD_REFRESH, "Ctrl+R");
        menu_bar.add_separator(acc_idx);
        menu_bar.add_item_action(acc_idx, "Quit", CMD_QUIT, "Alt+F4");

        let bd_idx = menu_bar.add_menu_title("Backdrop");
        menu_bar.add_check_item(bd_idx, "Windows Acrylic", CMD_BACKDROP_ACRYLIC, false, "");
        menu_bar.add_check_item(bd_idx, "Windows Mica", CMD_BACKDROP_MICA, false, "");
        menu_bar.add_check_item(bd_idx, "Windows Mica Alt", CMD_BACKDROP_MICA_ALT, false, "");
        menu_bar.add_check_item(bd_idx, "Solid (No Backdrop)", CMD_BACKDROP_SOLID, false, "");

        let th_idx = menu_bar.add_menu_title("Theme");
        for (i, tk) in ThemeKind::ALL.iter().enumerate() {
            menu_bar.add_check_item(th_idx, tk.title(), CMD_THEME_BASE + i as u64, false, "");
        }
        *self
            .ui
            .get_mut::<MenuBar>(controls.menu_bar)
            .expect("menu_bar") = menu_bar;
        let mut table_view = TableView::from_rows(
            vec![
                ("Date", 104.0),
                ("Counterparty", 224.0),
                ("Category", 118.0),
                ("Status", 90.0),
                ("Amount", 132.0),
            ],
            Vec::new(),
        );
        // Dates and counterparties repeat. The key cell follows the five painted
        // columns, retaining identity across settlements and ledger filters.
        table_view = table_view.with_key_column(5);
        if let Some(col) = table_view.table.column_mut(4) {
            col.align = Align::Right;
        }
        // The HIDL table is the last child of its stack. Retain the authored slot and
        // attach a styled TableView so row selection and context actions share the same data.
        let old = controls.transactions_table;
        let stack = self.ui.parent(old).expect("table stack");
        let style = self.ui.style(old).expect("table style").clone();
        assert!(self.ui.remove(old));
        let table = self.ui.add_child(stack, table_view);
        self.ui.set_style(table, style);
        self.ui.set_name(table, "transactions_table");
        controls.transactions_table = table;
        let account_names = self.data.account_names();
        let mut from_dd = dropdown_strings(account_names.clone());
        from_dd.set_selected(0);
        let mut to_dd = dropdown_strings(account_names);
        to_dd.set_selected(1);
        *self
            .ui
            .get_mut::<Dropdown<String>>(controls.from_account)
            .expect("from_account") = from_dd;
        *self
            .ui
            .get_mut::<Dropdown<String>>(controls.to_account)
            .expect("to_account") = to_dd;
        if let Some(amount) = self.ui.get_mut::<NumericBox>(controls.amount_box) {
            amount.drag_step = 50.0;
        }
        let mut status_bar_widget = StatusBar::new();
        let bd_slot = status_bar_widget.add("Backdrop: Negotiating...", false);
        let th_slot = status_bar_widget.add(format!("Theme: {}", self.active_theme.id()), false);
        let sync_slot = status_bar_widget.add(format!("$(check) Synced {}", utc_hms()), true);
        self.status = StatusSlots {
            backdrop: bd_slot,
            theme: th_slot,
            sync: sync_slot,
        };
        *self
            .ui
            .get_mut::<StatusBar>(controls.status_bar)
            .expect("status_bar") = status_bar_widget;
        let graph = self
            .ui
            .get_mut::<Graph>(controls.spend_graph)
            .expect("spend_graph");
        graph.set_bars(12);
        graph.count = 12;
        graph.top = 5000.;
        graph.line = 3200.;
        graph.budget = 3200.;
        graph.boxed = true;
        for (i, value) in self.data.daily_outflows.iter().copied().enumerate() {
            graph.set(i, value, value * 1.08);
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
        let submission = (request, is_light);
        if self.submitted_backdrop != Some(submission)
            && let Some(queue) = c.resources.get::<DesktopCommandQueue>()
        {
            let tint = if is_light {
                Color::rgba(0.95, 0.97, 1.0, 0.42)
            } else {
                Color::rgba(0.08, 0.10, 0.14, 0.48)
            };
            queue.set_prefer_sdr_backdrop(true);
            queue.set_clean_acrylic(false);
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
        let sidebar = c.sidebar;
        let kpi_cards = c.kpi_cards;
        let ledger_card = c.ledger_card;
        let transfer_card = c.transfer_card;
        let transactions_table = c.transactions_table;
        let status_bar = c.status_bar;
        let menu_bar = c.menu_bar;
        let btn_acrylic = c.btn_acrylic;
        let btn_mica = c.btn_mica;
        let btn_solid = c.btn_solid;

        if let Some(p) = self.ui.get_mut::<Panel>(sidebar) {
            p.color = Some(palette.rail_bg);
            p.outline = Some(palette.border);
        }
        for card in kpi_cards {
            if let Some(p) = self.ui.get_mut::<Panel>(card) {
                p.color = Some(palette.card_bg);
                p.outline = Some(palette.border);
            }
        }
        for card in [ledger_card, transfer_card] {
            if let Some(p) = self.ui.get_mut::<Panel>(card) {
                p.color = Some(palette.card_bg);
                p.outline = Some(palette.border);
            }
        }

        let make_glass = |tint: Color| -> Option<GlassParams> {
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
            Some(base.with_radius(10.0).with_tint(tint))
        };
        self.ui.set_glass(sidebar, make_glass(palette.rail_bg));
        for card in kpi_cards {
            self.ui.set_glass(card, make_glass(palette.card_bg));
        }
        for card in [ledger_card, transfer_card] {
            self.ui.set_glass(card, make_glass(palette.card_bg));
        }
        self.ui.set_popup_glass(make_glass(palette.card_bg));

        let theme = self.ui.theme;
        if let Some(tv) = self.ui.get_mut::<TableView>(transactions_table) {
            let warn = theme.warning();
            let pos = theme.success;
            let neg = theme.danger;
            let muted = theme.readable_muted();
            tv.set_cell_style(Some(CellStyler::new(move |row, col| match col {
                3 if row.get(3).is_some_and(|s| s == "Pending") => CellStyle::colored(warn),
                3 => CellStyle::colored(muted),
                4 if row.get(4).is_some_and(|s| s.starts_with('-')) => CellStyle::colored(neg),
                4 => CellStyle::colored(pos),
                _ => CellStyle::default(),
            })));
        }

        // Keep backdrop quick-toggle buttons neutral, matching C# BankScene.
        for id in [btn_acrylic, btn_mica, btn_solid] {
            if let Some(b) = self.ui.get_mut::<Button>(id) {
                b.primary = false;
                b.set_selected(false);
            }
        }

        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            let bd_text = if reduce && self.requested_backdrop.is_translucent() {
                format!(
                    "$(sparkle) Backdrop: {} (Reduced Transparency)",
                    self.requested_backdrop.label()
                )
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
            bar.set_text(
                self.status.theme,
                format!("Theme: {}", self.active_theme.id()),
            );
        }

        // Sync checkmarks on Backdrop and Theme menus.
        if let Some(menu) = self.ui.get_mut::<MenuBar>(menu_bar) {
            if let Some(bd_menu) = menu.menu_mut(1) {
                for item in &mut bd_menu.items {
                    item.checked = match item.id {
                        Some(CMD_BACKDROP_ACRYLIC) => {
                            self.requested_backdrop == BackdropKind::Acrylic
                        }
                        Some(CMD_BACKDROP_MICA) => self.requested_backdrop == BackdropKind::Mica,
                        Some(CMD_BACKDROP_MICA_ALT) => {
                            self.requested_backdrop == BackdropKind::MicaAlt
                        }
                        Some(CMD_BACKDROP_SOLID) => self.requested_backdrop == BackdropKind::Solid,
                        _ => false,
                    };
                }
            }
            if let Some(th_menu) = menu.menu_mut(2) {
                for (i, item) in th_menu.items.iter_mut().enumerate() {
                    item.checked = ThemeKind::ALL
                        .get(i)
                        .is_some_and(|tk| *tk == self.active_theme);
                }
            }
        }
    }

    fn fit_layout(&mut self, viewport: Rect) {
        let size = viewport.size();
        if size.x <= 0.0 || size.y <= 0.0 || (size - self.last_viewport).length_squared() < 0.25 {
            return;
        }
        self.last_viewport = size;
        let c = self.c();
        let shell = c.shell;
        let sidebar = c.sidebar;
        let kpi_cards = c.kpi_cards;
        let vault_prog = c.vault_prog;
        let alloc_bar = c.alloc_bar;
        let spend_graph = c.spend_graph;
        let ledger_card = c.ledger_card;
        let transfer_card = c.transfer_card;
        let transactions_table = c.transactions_table;
        let fields = [
            c.from_account,
            c.to_account,
            c.amount_box,
            c.memo_box,
            c.send_btn,
        ];

        let shell_h = (size.y - TITLE_BAR_H - STATUS_BAR_H).max(260.0);
        if let Some(st) = self.ui.style_mut(shell) {
            st.size = vec2(size.x, shell_h);
        }

        let rail_w = (size.x * 0.17).clamp(195.0, 235.0);
        let inner_w = (size.x - rail_w - 42.0).max(420.0);
        let inner_h = (shell_h - 20.0).max(240.0);

        if let Some(st) = self.ui.style_mut(sidebar) {
            st.size = vec2(rail_w, inner_h);
        }

        let kpi_h = 118.0;
        let kpi_w = ((inner_w - 36.0) / 4.0).max(130.0);
        for card in kpi_cards {
            if let Some(st) = self.ui.style_mut(card) {
                st.size = vec2(kpi_w, kpi_h);
            }
        }
        for w in [vault_prog, alloc_bar, spend_graph] {
            if let Some(st) = self.ui.style_mut(w) {
                st.size.x = (kpi_w - 28.0).max(80.0);
            }
        }

        let lower_h = (inner_h - kpi_h - 14.0).max(200.0);
        let transfer_w = (inner_w * 0.30).clamp(275.0, 340.0);
        let ledger_w = (inner_w - transfer_w - 14.0).max(300.0);

        if let Some(st) = self.ui.style_mut(ledger_card) {
            st.size = vec2(ledger_w, lower_h);
        }
        if let Some(st) = self.ui.style_mut(transfer_card) {
            st.size = vec2(transfer_w, lower_h);
        }
        // bank.layout.hor gives each field the initial 340 px card width minus both
        // 16 px insets. Resize the fields with the card, including its button.
        for field in fields {
            self.ui.style_mut(field).expect("transfer field").size.x = transfer_w - 32.;
        }
        // A filled table also contributes its authored size to stack measurement.
        // Reserve the filter row (34), gap (10) and both card insets (32).
        let extent = vec2(ledger_w - 32., lower_h - 76.);
        self.ui.style_mut(transactions_table).expect("ledger").size = extent;
        if let Some(tv) = self.ui.get_mut::<TableView>(transactions_table) {
            // Keep dates, amounts and statuses readable. Let the real table
            // scroll horizontally once even the compact columns no longer fit.
            let compact = [104., 132., 113., 72., 110.];
            let extra = (extent.x - 6. - compact.iter().sum::<f32>()).max(0.);
            for (i, (minimum, weight)) in
                compact.into_iter().zip([0., 92., 5., 18., 22.]).enumerate()
            {
                if let Some(col) = tv.table.column_mut(i) {
                    col.width = minimum + extra * weight / 137.;
                }
            }
            let body_height = (extent.y - tv.header_height()).max(0.);
            tv.table.set_viewport_height(body_height);
        }
    }

    fn refresh_all(&mut self) {
        let total = self.data.total_cents();
        let vault = self.data.vault_cents();
        let op = self.data.accounts.first().map_or(0, |a| a.balance_cents);
        let eq = self.data.accounts.get(2).map_or(0, |a| a.balance_cents);

        let c = self.c();
        let balance_val = c.balance_val;
        let vault_val = c.vault_val;
        let vault_prog = c.vault_prog;
        let alloc_bar = c.alloc_bar;
        let status_bar = c.status_bar;

        if let Some(ro) = self.ui.get_mut::<Readout>(balance_val) {
            ro.value = format_cents_plain(total);
        }
        if let Some(ro) = self.ui.get_mut::<Readout>(vault_val) {
            ro.value = format_cents_whole(vault);
        }
        if let Some(pb) = self.ui.get_mut::<ProgressBar>(vault_prog) {
            pb.value = (vault as f32 / 10_000_000.0).clamp(0.0, 1.0);
        }
        if let Some(seg) = self.ui.get_mut::<SegmentBar>(alloc_bar) {
            seg.clear();
            seg.whole = (total.max(1) as f32) / 100.0;
            seg.add(op as f32 / 100.0, Color::rgb(0.32, 0.65, 1.0), None);
            seg.add(vault as f32 / 100.0, Color::rgb(0.32, 0.84, 0.60), None);
            seg.add(eq as f32 / 100.0, Color::rgb(0.94, 0.68, 0.30), None);
        }
        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            bar.set_text(self.status.sync, format!("$(check) Synced {}", utc_hms()));
        }
        self.rebuild_transactions_table();
    }

    fn rebuild_transactions_table(&mut self) {
        self.last_table_click = None;
        let filtered = self.data.filtered_transactions();
        self.visible_tx_indices = filtered.iter().map(|(idx, _)| *idx).collect();
        let rows: Vec<Vec<String>> = filtered
            .into_iter()
            .map(|(_, tx)| {
                let mut cells = tx.to_row();
                cells.push(tx.ref_code.clone());
                cells
            })
            .collect();
        let table_id = self.c().transactions_table;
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

    fn submit_transfer(&mut self) {
        let c = self.c();
        let from_idx = self
            .ui
            .get::<Dropdown<String>>(c.from_account)
            .and_then(|d| d.selected())
            .unwrap_or(0);
        let to_idx = self
            .ui
            .get::<Dropdown<String>>(c.to_account)
            .and_then(|d| d.selected())
            .unwrap_or(1);
        let amount = self
            .ui
            .get::<NumericBox>(c.amount_box)
            .map_or(0.0, |n| n.value.max(0.0));
        let memo_id = c.memo_box;
        let memo = self
            .ui
            .get::<TextBox>(memo_id)
            .map(|t| t.text().to_owned())
            .unwrap_or_default();

        match self.data.submit_transfer(from_idx, to_idx, amount, &memo) {
            Ok(tx) => {
                if let Some(tb) = self.ui.get_mut::<TextBox>(memo_id) {
                    tb.set_text("");
                }
                self.notify(
                    format!("Submitting ${amount:.2} transfer..."),
                    "sync",
                    Tone::Info,
                );
                self.settlements.schedule(tx, self.waker.clone());
            }
            Err(msg) => {
                self.notify(msg, "warning", Tone::Warning);
            }
        }
    }

    fn show_receipt_dialog(&mut self, source_row: usize) {
        let Some(&tx_idx) = self.visible_tx_indices.get(source_row) else {
            return;
        };
        let Some(tx) = self.data.transactions.get(tx_idx).cloned() else {
            return;
        };
        let body = format!(
            "Date: {}\nCounterparty: {}\nCategory: {}\nStatus: {}\nAmount: {}",
            tx.date,
            tx.counterparty,
            tx.category,
            tx.status,
            tx.amount_formatted()
        );
        let dialog_id = self.c().receipt_dialog;
        if let Some(dlg) = self.ui.get_mut::<Dialog>(dialog_id) {
            *dlg = Dialog::info(format!("Receipt {}", tx.ref_code), body);
        }
        self.ui.set_visible(dialog_id, true);
        self.ui.set_modal(dialog_id, true);
    }

    fn show_context_popup(&mut self, source_row: usize, at: Vec2) {
        let Some(&tx_idx) = self.visible_tx_indices.get(source_row) else {
            return;
        };
        let Some(tx) = self.data.transactions.get(tx_idx).cloned() else {
            return;
        };
        self.context_ref_code = Some(tx.ref_code.clone());
        let dialog_id = self.c().context_dialog;
        if let Some(dlg) = self.ui.get_mut::<Dialog>(dialog_id) {
            let mut popup = Dialog::popup(
                format!("Transaction {}", tx.ref_code),
                format!("{}  •  {}", tx.counterparty, tx.amount_formatted()),
                vec![
                    DialogChoice::new("View Receipt"),
                    DialogChoice::new("Flag for Review"),
                    DialogChoice::new("Close"),
                ],
            );
            popup.place_at(at, 20.0);
            *dlg = popup;
        }
        self.ui.set_visible(dialog_id, true);
        self.ui.set_modal(dialog_id, true);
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
                self.notify("Balances and transactions refreshed.", "sync", Tone::Info);
            }
            CMD_QUIT => commands.exit(),
            CMD_BACKDROP_ACRYLIC => self.set_backdrop(BackdropKind::Acrylic),
            CMD_BACKDROP_MICA => self.set_backdrop(BackdropKind::Mica),
            CMD_BACKDROP_MICA_ALT => self.set_backdrop(BackdropKind::MicaAlt),
            CMD_BACKDROP_SOLID => self.set_backdrop(BackdropKind::Solid),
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
        let nav_buttons = c.nav_buttons;
        let filter_buttons = c.filter_buttons;
        let btn_acrylic = c.btn_acrylic;
        let btn_mica = c.btn_mica;
        let btn_solid = c.btn_solid;
        let send_btn = c.send_btn;
        let transactions_table = c.transactions_table;
        let receipt_dialog = c.receipt_dialog;
        let context_dialog = c.context_dialog;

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
            Action::Pressed if nav_buttons.contains(&source) => {
                const NAV_ICONS: [&str; 5] =
                    ["home", "credit-card", "lock", "arrow-swap", "file-text"];
                let mut picked_label = String::new();
                let mut picked_icon = "home";
                for (i, &id) in nav_buttons.iter().enumerate() {
                    if let Some(b) = self.ui.get_mut::<Button>(id) {
                        b.primary = false;
                        b.set_selected(id == source);
                        if id == source {
                            picked_label = b.label.clone();
                            picked_icon = NAV_ICONS[i];
                        }
                    }
                }
                if !picked_label.is_empty() {
                    self.notify(
                        format!("Switched view to {picked_label}"),
                        picked_icon,
                        Tone::Info,
                    );
                }
            }
            Action::Pressed if source == btn_acrylic => self.set_backdrop(BackdropKind::Acrylic),
            Action::Pressed if source == btn_mica => self.set_backdrop(BackdropKind::Mica),
            Action::Pressed if source == btn_solid => self.set_backdrop(BackdropKind::Solid),
            Action::Pressed if filter_buttons.contains(&source) => {
                let filters = [
                    LedgerFilter::All,
                    LedgerFilter::Credits,
                    LedgerFilter::Debits,
                    LedgerFilter::Pending,
                ];
                for (i, &id) in filter_buttons.iter().enumerate() {
                    if let Some(b) = self.ui.get_mut::<Button>(id) {
                        b.primary = false;
                        b.set_selected(id == source);
                    }
                    if id == source {
                        self.data.filter = filters[i];
                        if let Some(b) = self.ui.get_mut::<Button>(id) {
                            b.label = self.data.filter.label().to_owned();
                        }
                    }
                }
                self.rebuild_transactions_table();
            }
            Action::Pressed if source == send_btn => self.submit_transfer(),
            Action::Selected(row) if source == transactions_table => {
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
                    self.show_receipt_dialog(row);
                }
            }
            Action::Submitted(_) if source == transactions_table => {
                let current = self
                    .ui
                    .get::<TableView>(transactions_table)
                    .and_then(|tv| tv.table.current_row());
                if let Some(row) = current {
                    self.show_receipt_dialog(row);
                }
            }
            _ if source == receipt_dialog => {
                let closed = self
                    .ui
                    .get::<Dialog>(receipt_dialog)
                    .is_some_and(|d| !d.is_open());
                if closed {
                    self.ui.set_visible(receipt_dialog, false);
                    self.ui.set_modal(receipt_dialog, false);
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
                        if index == 0 {
                            if let Some(tx_idx) = self.context_ref_code.take().and_then(|id| {
                                self.data
                                    .transactions
                                    .iter()
                                    .position(|item| item.ref_code == id)
                            }) {
                                if let Some(vis) =
                                    self.visible_tx_indices.iter().position(|&i| i == tx_idx)
                                {
                                    self.show_receipt_dialog(vis);
                                }
                            }
                        } else if index == 1 {
                            self.notify(
                                "Flagged transaction for compliance review.",
                                "flag",
                                Tone::Warning,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn sync_modal_dialogs(&mut self) {
        let c = self.c();
        for dialog_id in [c.receipt_dialog, c.context_dialog] {
            if self.ui.is_visible(dialog_id)
                && self
                    .ui
                    .get::<Dialog>(dialog_id)
                    .is_some_and(|d| !d.is_open())
            {
                self.ui.set_visible(dialog_id, false);
                self.ui.set_modal(dialog_id, false);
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
        let table_id = self.c().transactions_table;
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
            self.show_context_popup(row, at);
        }
    }
}

impl Scene for BankScene {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        if self.waker.is_none() {
            self.waker = c.resources.get::<WakeHandle>().cloned().map(waker_for);
        }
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

        // Hotkeys: Ctrl+R refreshes balances, Alt+F4 quits.
        if c.input.pressed(Key::R) && c.input.modifiers.primary() {
            self.handle_command(CMD_REFRESH, c.commands);
        }
        if c.input.pressed(Key::F4) && c.input.modifiers.alt {
            self.handle_command(CMD_QUIT, c.commands);
        }

        let settled = self.settlements.drain();
        if !settled.is_empty() {
            for tx in settled {
                let msg = format!(
                    "Transfer settled: {} ({})",
                    tx.counterparty,
                    tx.amount_formatted()
                );
                self.data.transactions.insert(0, tx);
                self.notify(msg, "check", Tone::Success);
            }
            self.refresh_all();
            c.request_redraw();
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

fn parse_args() -> (ThemeKind, BackdropKind) {
    let mut theme = ThemeKind::AcrylicDark;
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
    let mut config = EngineConfig::new("Meridian Private Bank", 1360, 860).application();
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
    let result = engine.run(BankScene::new(theme, backdrop));
    #[cfg(target_arch = "wasm32")]
    if let Err(ref err) = result {
        web_sys::console::error_1(&format!("AcrylicBank failed: {err}").into());
    }
    result
}

#[cfg(test)]
mod live_table_tests {
    use super::*;

    fn scene(engine: &GameEngine) -> &BankScene {
        engine.scenes.active::<BankScene>().unwrap()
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
            GameEngine::new(EngineConfig::new("Desktop workflow", 1360, 860).application());
        engine.resize([1360, 860], 1.);
        engine.start(BankScene::new(ThemeKind::default(), BackdropKind::Solid));
        engine.tick(0.016);
        let c = scene(&engine).c();
        let (table, card, dialog) = (c.transactions_table, c.ledger_card, c.receipt_dialog);

        let (buttons, transfer, fields) = {
            let c = scene(&engine).c();
            (
                c.filter_buttons,
                c.transfer_card,
                [
                    c.from_account,
                    c.to_account,
                    c.amount_box,
                    c.memo_box,
                    c.send_btn,
                ],
            )
        };
        for size in [[1100, 700], [1360, 860], [1100, 700]] {
            engine.resize(size, 1.);
            engine.tick(0.016);
            let ui = &scene(&engine).ui;
            for id in fields {
                inside(ui, transfer, id);
            }
            inside(ui, card, table);
        }
        for (button, filter, count) in [
            (buttons[1], LedgerFilter::Credits, 4),
            (buttons[2], LedgerFilter::Debits, 5),
            (buttons[3], LedgerFilter::Pending, 1),
            (buttons[0], LedgerFilter::All, 9),
            (buttons[2], LedgerFilter::Debits, 5),
        ] {
            let p = scene(&engine).ui.bounds(button).unwrap().center();
            click(&mut engine, button, p);
            let app = scene(&engine);
            assert_eq!(app.data.filter, filter);
            assert_eq!(app.visible_tx_indices.len(), count);
            assert_eq!(
                app.ui.get::<TableView>(table).unwrap().table.rows().len(),
                count
            );
            for &i in &app.visible_tx_indices {
                assert!(filter.matches(&app.data.transactions[i]));
            }
        }
        // Sort using the actual header, then take the first displayed debit.
        let bounds = scene(&engine).ui.bounds(table).unwrap();
        let header = vec2(bounds.x + 125., bounds.y + 12.);
        click(&mut engine, table, header);
        let app = scene(&engine);
        let view = app.ui.get::<TableView>(table).unwrap();
        assert_eq!(view.table.sort_state().unwrap().column, 1);
        let source = view.table.visible_row(0).unwrap();
        let expected = &app.data.transactions[app.visible_tx_indices[source]];
        assert_eq!(expected.counterparty, "Apple Developer Program");
        assert_eq!(view.table.rows()[source][5], expected.ref_code);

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
        assert_eq!(app.context_ref_code.as_deref(), Some("TX-90402"));
        assert!(app.ui.is_modal(app.c().context_dialog));
    }

    #[test]
    fn sorted_filtered_scrolled_popup_survives_insert() {
        let mut app = BankScene::new(ThemeKind::default(), BackdropKind::Solid);
        app.build_ui();
        app.data.filter = LedgerFilter::Debits;
        app.rebuild_transactions_table();
        let table = app.c().transactions_table;
        let (source, point) = {
            let view = app.ui.get_mut::<TableView>(table).unwrap();
            assert!(view.sort_column(1, None));
            let height = view.table.row_height();
            view.table.set_viewport_height(2. * height);
            view.table.set_scroll_y(height);
            let bounds = Rect::new(30., 50., 1400., view.header_height() + 2. * height);
            let point = vec2(75., bounds.y + view.header_height() + height * 0.5);
            let source = view
                .source_row_at(bounds, point)
                .expect("first displayed row");
            assert_eq!(view.table.rows()[source][1], "AWS Cloud Services");
            view.table.select_visible_row(1, Default::default());
            assert_eq!(view.table.current_row(), Some(source));
            (source, point)
        };
        app.show_context_popup(source, point);
        assert_eq!(app.context_ref_code.as_deref(), Some("TX-90477"));
        let tx = app
            .data
            .submit_transfer(0, 1, 1., "AAA settlement")
            .unwrap();
        app.data.transactions.insert(0, tx);
        app.rebuild_transactions_table();
        let view = app.ui.get::<TableView>(table).unwrap();
        assert_eq!(view.table.sort_state().unwrap().column, 1);
        let source = view.table.current_row().unwrap();
        assert!(view.table.is_selected(source));
        assert_eq!(view.table.rows()[source][1], "AWS Cloud Services");
        assert_eq!(
            app.data.transactions[app.visible_tx_indices[source]].ref_code,
            app.context_ref_code.unwrap()
        );
    }

    #[test]
    fn backdrop_buttons_stay_neutral_and_nav_filters_use_selected_state() {
        let mut app = BankScene::new(ThemeKind::default(), BackdropKind::Solid);
        app.build_ui();
        let c = app.c();
        let (backdrop_btns, nav_btns, filter_btns, send_btn, status_bar) = (
            [c.btn_acrylic, c.btn_mica, c.btn_solid],
            c.nav_buttons,
            c.filter_buttons,
            c.send_btn,
            c.status_bar,
        );
        assert!(app.ui.get::<Button>(send_btn).unwrap().primary);
        assert_eq!(
            app.ui.get::<StatusBar>(status_bar).unwrap().text(0),
            "Backdrop: None (Off)"
        );
        for bd in [BackdropKind::Solid, BackdropKind::Acrylic, BackdropKind::Mica] {
            app.set_backdrop(bd);
            for id in backdrop_btns {
                let b = app.ui.get::<Button>(id).unwrap();
                assert!(!b.primary && !b.selected(), "{bd:?} made backdrop button highlighted");
            }
        }
        assert!(app.ui.get::<Button>(nav_btns[0]).unwrap().selected());
        assert!(!app.ui.get::<Button>(nav_btns[0]).unwrap().primary);
        assert!(app.ui.get::<Button>(filter_btns[0]).unwrap().selected());
        assert!(!app.ui.get::<Button>(filter_btns[0]).unwrap().primary);

        let mut cmds = horizon::SceneCommands::default();
        app.handle_action(nav_btns[1], Action::Pressed, None, &mut cmds);
        for (i, id) in nav_btns.iter().enumerate() {
            let b = app.ui.get::<Button>(*id).unwrap();
            assert!(!b.primary);
            assert_eq!(b.selected(), i == 1);
        }
        app.handle_action(filter_btns[2], Action::Pressed, None, &mut cmds);
        for (i, id) in filter_btns.iter().enumerate() {
            let b = app.ui.get::<Button>(*id).unwrap();
            assert!(!b.primary);
            assert_eq!(b.selected(), i == 2);
        }
        // Preserve all 5 painted columns plus hidden key column = 6 cells per row.
        let view = app.ui.get::<TableView>(app.c().transactions_table).unwrap();
        assert_eq!(view.table.rows()[0].len(), 6);
    }
}
