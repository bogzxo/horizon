//! Contracts of the table, the form panel and the tab strip that the C# `Table`, `FormPanel`/`SettingRow.Cards` and
//! `TabStrip` have and the Rust widgets were missing: `text_scale` and `freeze_first` of a table, `text_scale` and the
//! card grid (`FormKind::Cards`) of a form, `text_scale` and `max_tab_width` of a tab strip with its overflow. See
//! `docs/coverage/table-forms.md` for what each one maps to. Pointer and key input goes through [`Ui::update`], the
//! way a window delivers it, wherever the widget's geometry is private.

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Scroll, ScrollPhase, ScrollUnit};
use horizon_layout::Style;
use horizon_ui::choices::{Column, SortDirection, TabItem, TabStrip, Table};
use horizon_ui::forms::{FormField, FormKind, FormPanel, FormValue};
use horizon_ui::lists::{TabStripView, TableView};
use horizon_ui::look::{height, text};
use horizon_ui::{Action, Theme, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

struct Rig {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}

impl Rig {
    fn new(widget: impl Widget, size: Vec2) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                size,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        Self {
            ui,
            input,
            id,
            time: 0.0,
        }
    }

    fn bounds(&self) -> Rect {
        self.ui.bounds(self.id).expect("laid out")
    }

    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }

    /// A frame with nothing happening, for what a widget does on its tick.
    fn idle(&mut self) {
        self.input.end_frame();
        self.time += 0.02;
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn click(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn key(&mut self, key: Key) {
        self.input.end_frame();
        self.time += 0.02;
        self.input
            .push_at(self.time, InputEvent::Modifiers(Modifiers::default()));
        self.input.push_at(self.time, InputEvent::key(key, true));
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0e-3
}

fn wide_table(rows: usize) -> TableView {
    TableView::from_rows(
        vec![("Name", 200.0), ("Size", 200.0), ("Kind", 200.0)],
        (0..rows)
            .map(|i| vec![format!("n{i}"), format!("{i}"), format!("k{i}")])
            .collect(),
    )
}

// ---- Table: text_scale ----------------------------------------------------------------------------------------

#[test]
fn table_text_scale_scales_the_row_height_until_one_is_set() {
    // C# Table.RowHeight is 0 (the font's line times the scale plus padding) until it is set.
    let mut table = Table::new(
        vec![Column::new("a", "A", 80.0)],
        vec![vec!["x".to_owned()]],
    );
    let base = table.row_height();
    assert!(near(table.scale_of_text(), 1.0), "0 is the default");
    table.set_text_scale(2.0);
    assert!(
        near(table.row_height(), (base * 2.0).round()),
        "rows follow the scale"
    );
    table.set_row_height(30.0);
    table.set_text_scale(3.0);
    assert!(
        near(table.row_height(), 30.0),
        "a row height that was set is kept"
    );
    assert!(table.has_row_height());
    table.set_row_height_auto();
    assert!(
        near(table.row_height(), (base * 3.0).round()),
        "auto again follows the scale"
    );
    table.set_text_scale(-1.0);
    assert!(
        near(table.text_scale(), 0.0),
        "a scale that means nothing is the default"
    );
    assert!(near(table.row_height(), base));
}

#[test]
fn table_view_header_grows_with_the_text_scale() {
    let plain = wide_table(3);
    let big = wide_table(3).with_text_scale(2.0);
    assert!(near(plain.header_height(), 28.0));
    assert!(near(big.header_height(), 56.0));
    assert!(near(big.text_scale(), 2.0));
    let font = Font::mono();
    let measured = |view: &TableView| view.measure(&font, vec2(400.0, 300.0)).y;
    assert!(
        measured(&big) > measured(&plain) || measured(&big) >= 320.0,
        "a bigger table is no shorter"
    );
}

// ---- Table: freeze_first -------------------------------------------------------------------------------------

#[test]
fn freeze_first_is_a_switch_and_defaults_to_on_like_c_sharp() {
    let mut view = wide_table(3);
    assert!(view.freeze_first(), "C# Table.FreezeFirst is true");
    view.set_freeze_first(false);
    assert!(!view.freeze_first() && !view.table.freeze_first());
    assert!(wide_table(3).with_freeze_first(true).freeze_first());
}

#[test]
fn a_first_column_as_wide_as_the_table_is_not_frozen_or_the_rest_would_be_out_of_reach() {
    let view = TableView::from_rows(
        vec![("A", 280.0), ("B", 200.0)],
        (0..5)
            .map(|i| vec![format!("a{i}"), format!("b{i}")])
            .collect(),
    );
    assert!(view.freeze_first(), "it is asked to be frozen");
    let mut rig = Rig::new(view, vec2(300.0, 200.0));
    let b = rig.bounds();
    rig.step(InputEvent::moved(b.center()));
    rig.ui
        .get_mut::<TableView>(rig.id)
        .unwrap()
        .table
        .set_scroll_x(200.0);
    rig.click(vec2(b.x + 150.0, b.y + 10.0));
    let table = &rig.ui.get::<TableView>(rig.id).unwrap().table;
    assert_ne!(table.columns()[1].sort_direction, SortDirection::None);
    assert_eq!(table.columns()[0].sort_direction, SortDirection::None);
}

#[test]
fn a_header_click_over_the_frozen_column_sorts_the_first_column_even_when_scrolled_along() {
    for (freeze, sorted) in [(true, 0usize), (false, 1usize)] {
        let mut view = wide_table(20);
        view.set_freeze_first(freeze);
        let mut rig = Rig::new(view, vec2(300.0, 200.0));
        let b = rig.bounds();
        // One event lets the table learn how wide it is, then it is scrolled one column along.
        rig.step(InputEvent::moved(b.center()));
        rig.ui
            .get_mut::<TableView>(rig.id)
            .unwrap()
            .table
            .set_scroll_x(200.0);
        let at = vec2(b.x + 20.0, b.y + 10.0);
        rig.click(at);
        let table = &rig.ui.get::<TableView>(rig.id).unwrap().table;
        for (i, column) in table.columns().iter().enumerate() {
            assert_eq!(
                column.sort_direction != SortDirection::None,
                i == sorted,
                "freeze {freeze}: column {i}"
            );
        }
    }
}

// ---- FormPanel: text_scale ----------------------------------------------------------------------------------

fn form_with(kind: FormKind) -> FormPanel {
    let mut panel = FormPanel::new();
    panel.push_field(FormField::new("mode", "Mode", kind));
    panel
}

#[test]
fn form_text_scale_scales_rows_and_the_height_it_measures() {
    let font = Font::mono();
    let mut panel = form_with(FormKind::Text);
    let base_row = panel.row_height();
    let base = panel.measure(&font, vec2(400.0, 0.0)).y;
    panel.set_text_scale(2.0);
    assert!(near(panel.row_height(), base_row * 2.0));
    assert!(panel.measure(&font, vec2(400.0, 0.0)).y > base);
    panel.set_text_scale(0.0);
    assert!(near(panel.row_height(), base_row), "0 is the default again");
    assert!(near(
        FormPanel::new().with_text_scale(1.5).text_scale(),
        1.5
    ));
}

// ---- FormPanel: Cards ---------------------------------------------------------------------------------------

fn cards() -> FormKind {
    FormKind::cards(["Low", "Medium", "High", "Ultra", "Custom", "Debug"])
}

#[test]
fn cards_wrap_into_a_grid_so_a_narrow_form_is_taller_than_a_wide_one() {
    let font = Font::mono();
    let panel = form_with(cards());
    let wide = panel.measure(&font, vec2(900.0, 0.0)).y;
    let narrow = panel.measure(&font, vec2(360.0, 0.0)).y;
    assert!(narrow > wide, "six cards that don't fit one row go on more");
    let one_choice = form_with(FormKind::cards(["Only"]))
        .measure(&font, vec2(360.0, 0.0))
        .y;
    assert!(narrow > one_choice);
    assert_eq!(cards().choices().len(), 6);
}

#[test]
fn cards_are_edited_with_the_arrow_keys_and_say_so() {
    let mut panel = form_with(cards());
    assert!(panel.focus_field("mode"));
    let mut rig = Rig::new(panel, vec2(520.0, 300.0));
    rig.ui.set_focus(Some(rig.id));
    rig.idle();
    rig.actions();

    rig.key(Key::Right);
    let panel = rig.ui.get::<FormPanel>(rig.id).unwrap();
    assert_eq!(
        panel.value("mode").and_then(FormValue::as_text),
        Some("Low")
    );
    let actions = rig.actions();
    assert!(actions.iter().any(|a| matches!(a, Action::Changed)));
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, Action::Custom(s) if s == "changed:mode"))
    );

    rig.key(Key::Right);
    rig.key(Key::End);
    let panel = rig.ui.get::<FormPanel>(rig.id).unwrap();
    assert_eq!(
        panel.value("mode").and_then(FormValue::as_text),
        Some("Debug")
    );
    rig.key(Key::Home);
    let panel = rig.ui.get::<FormPanel>(rig.id).unwrap();
    assert_eq!(
        panel.value("mode").and_then(FormValue::as_text),
        Some("Low")
    );
}

#[test]
fn a_read_only_cards_field_is_not_edited() {
    let mut panel = FormPanel::new();
    panel.push_field(FormField::new("mode", "Mode", cards()).read_only(true));
    panel.set_value("mode", FormValue::Text("High".into()));
    let _ = panel.focus_field("mode");
    let mut rig = Rig::new(panel, vec2(520.0, 300.0));
    rig.ui.set_focus(Some(rig.id));
    rig.key(Key::Left);
    let panel = rig.ui.get::<FormPanel>(rig.id).unwrap();
    assert_eq!(
        panel.value("mode").and_then(FormValue::as_text),
        Some("High")
    );
}

#[test]
fn a_value_that_is_no_card_is_flagged_and_a_card_clears_it() {
    let mut panel = form_with(cards());
    panel.set_value("mode", FormValue::Text("Insane".into()));
    panel.validate_choices();
    assert_eq!(
        panel.error("mode"),
        Some("'Insane' is not one of the choices")
    );
    panel.set_value("mode", FormValue::Text("High".into()));
    panel.validate_choices();
    assert!(panel.error("mode").is_none());
    let mut other = form_with(FormKind::choice(["a", "b"]));
    other.set_value("mode", FormValue::Text("c".into()));
    other.validate_choices();
    assert!(
        other.has_errors(),
        "a dropdown's value is checked the same way"
    );
}

// ---- TabStripView ------------------------------------------------------------------------------------------

fn strip(count: usize) -> TabStrip {
    TabStrip::new(
        (0..count)
            .map(|i| TabItem::new(format!("t{i}"), format!("document-{i}.hor")))
            .collect(),
    )
}

#[test]
fn tab_text_scale_scales_the_height_and_the_tabs() {
    let font = Font::mono();
    let bounds = Rect::new(0.0, 0.0, 2000.0, 80.0);
    let plain = strip(2);
    let big = strip(2).with_text_scale(2.0);
    // The table of the look says how high a strip is, 36 and no longer 32, so that a tab is as easy to hit as a button.
    assert!(near(plain.tab_height(), height::STRIP));
    assert!(near(big.tab_height(), height::STRIP * 2.0));
    assert!(near(big.tab_bounds(&font, bounds, 0).height, height::STRIP * 2.0));
    assert!(big.tab_bounds(&font, bounds, 0).width > plain.tab_bounds(&font, bounds, 0).width);
    assert!(near(
        TabStripView::new(strip(1))
            .with_text_scale(0.0)
            .text_scale(),
        0.0
    ));
}

#[test]
fn max_tab_width_limits_a_long_tab_and_leaves_a_short_one() {
    let font = Font::mono();
    let bounds = Rect::new(0.0, 0.0, 2000.0, 32.0);
    let mut tabs = TabStrip::new(vec![
        TabItem::new("a", "x"),
        TabItem::new("b", "a-very-long-file-name-that-would-take-the-strip.hor"),
    ]);
    let free = tabs.tab_bounds(&font, bounds, 1).width;
    assert!(free > 160.0);
    tabs.set_max_tab_width(160.0);
    assert!(near(tabs.tab_bounds(&font, bounds, 1).width, 160.0));
    assert!(
        near(tabs.tab_bounds(&font, bounds, 0).width, 72.0),
        "a short tab keeps its width"
    );
    tabs.set_max_tab_width(0.0);
    assert!(
        near(tabs.tab_bounds(&font, bounds, 1).width, free),
        "0 lifts the limit"
    );
    tabs.set_max_tab_width(f32::NAN);
    assert!(near(tabs.max_tab_width(), 0.0));
    assert!(near(
        TabStripView::new(strip(1))
            .with_max_tab_width(90.0)
            .max_tab_width(),
        90.0
    ));
}

#[test]
fn tabs_that_do_not_fit_scroll_and_never_past_their_ends() {
    let font = Font::mono();
    let bounds = Rect::new(10.0, 0.0, 200.0, 32.0);
    let mut tabs = strip(10);
    let room = tabs.max_scroll(&font, bounds);
    assert!(room > 0.0, "ten tabs do not fit 200 units");
    assert!(near(tabs.tab_bounds(&font, bounds, 0).x, bounds.x));
    tabs.set_scroll_x(60.0);
    assert!(near(tabs.tab_bounds(&font, bounds, 0).x, bounds.x - 60.0));
    tabs.set_scroll_x(1.0e9);
    let last = tabs.tab_bounds(&font, bounds, 9);
    assert!(
        near(last.right(), bounds.right()),
        "the end of the strip stops at the edge"
    );
    assert!(near(
        strip(1).max_scroll(&font, Rect::new(0.0, 0.0, 800.0, 32.0)),
        0.0
    ));
}

#[test]
fn a_tab_that_is_scrolled_out_cannot_be_hit() {
    let font = Font::mono();
    let bounds = Rect::new(0.0, 0.0, 200.0, 32.0);
    let mut tabs = strip(10);
    tabs.set_scroll_x(1.0e9);
    let hit = tabs.tab_at(&font, bounds, vec2(10.0, 10.0));
    assert!(
        hit.is_some_and(|i| i >= 5),
        "what is under the strip's left edge is a late tab"
    );
    assert_eq!(tabs.tab_at(&font, bounds, vec2(500.0, 10.0)), None);
    let first = tabs.tab_bounds(&font, bounds, 0);
    assert!(
        first.right() <= bounds.x,
        "the first tab is out of the strip's sight"
    );
}

#[test]
fn the_active_tab_is_brought_into_sight_by_the_keyboard() {
    let mut view = TabStripView::new(strip(10));
    view.strip.set_active(0);
    let mut rig = Rig::new(view, vec2(220.0, 32.0));
    rig.ui.set_focus(Some(rig.id));
    rig.idle();
    assert!(near(
        rig.ui.get::<TabStripView>(rig.id).unwrap().strip.scroll_x(),
        0.0
    ));
    rig.key(Key::End);
    rig.idle();
    let view = rig.ui.get::<TabStripView>(rig.id).unwrap();
    assert_eq!(view.strip.active(), Some(9));
    assert!(
        view.strip.scroll_x() > 0.0,
        "the last tab was scrolled into sight"
    );
    // The widths of the titles are the Ui's font's, which is not the font a test makes up.
    let font = rig.ui.font.clone();
    let tab = view.strip.tab_bounds(&font, rig.bounds(), 9);
    assert!(tab.right() <= rig.bounds().right() + 1.0e-3);
}

#[test]
fn hidden_clipped_tabs_are_not_hit_but_the_open_one_always_is() {
    let font = Font::mono();
    let bounds = Rect::new(0.0, 0.0, 200.0, 32.0);
    let mut tabs = strip(10);
    tabs.set_active(0);
    let edge = (0..10)
        .find(|&i| {
            let r = tabs.tab_bounds(&font, bounds, i);
            i != 0 && r.x < bounds.right() - 2.0 && r.right() > bounds.right() + 1.0
        })
        .expect("a tab is cut off at the right edge");
    let at = vec2(bounds.right() - 1.0, 10.0);
    assert_eq!(tabs.tab_at(&font, bounds, at), Some(edge));
    tabs.set_hide_clipped_tabs(true);
    assert_eq!(tabs.tab_at(&font, bounds, at), None, "cut off, so left out");
    tabs.set_active(edge);
    assert_eq!(
        tabs.tab_at(&font, bounds, at),
        Some(edge),
        "the open one stays"
    );
    assert!(
        TabStripView::new(strip(1))
            .with_hide_clipped_tabs(true)
            .hide_clipped_tabs()
    );
}

#[test]
fn dragging_a_tab_to_the_edge_scrolls_the_strip_and_the_drop_counts_where_it_went() {
    let mut view = TabStripView::new(strip(10));
    view.strip.set_active(0);
    let mut rig = Rig::new(view, vec2(220.0, 32.0));
    let b = rig.bounds();
    rig.idle();
    let start = vec2(b.x + 20.0, b.y + 12.0);
    rig.step(InputEvent::moved(start));
    rig.step(InputEvent::mouse(MouseButton::Left, true, start));
    let edge = vec2(b.right() - 3.0, b.y + 12.0);
    rig.step(InputEvent::moved(vec2(b.x + 60.0, b.y + 12.0)));
    rig.step(InputEvent::moved(edge));
    for _ in 0..90 {
        rig.idle();
    }
    let scrolled = rig.ui.get::<TabStripView>(rig.id).unwrap().strip.scroll_x();
    assert!(
        scrolled > 0.0,
        "the strip followed the dragged tab to its edge"
    );
    rig.step(InputEvent::mouse(MouseButton::Left, false, edge));
    for _ in 0..4 {
        rig.idle();
    }
    let strip = &mut rig.ui.get_mut::<TabStripView>(rig.id).unwrap().strip;
    let moves = strip.take_tab_events();
    assert!(
        moves
            .iter()
            .any(|e| matches!(e, horizon_ui::panels::TabEvent::Moved { from: 0, to } if *to > 0)),
        "the tab was dropped further along than it was: {moves:?}"
    );
}

/// A trackpad sends a swipe in dozens of small events, and each of them went on by a tab.
#[test]
fn a_swipe_takes_whole_tabs_as_far_as_the_fingers_go() {
    let mut view = TabStripView::new(strip(10)).with_hide_clipped_tabs(true);
    view.strip.set_active(0);
    let mut rig = Rig::new(view, vec2(220.0, 32.0));
    let b = rig.bounds();
    rig.step(InputEvent::moved(vec2(b.x + 20.0, b.y + 12.0)));
    let tab = rig.ui.get::<TabStripView>(rig.id).unwrap().strip.tab_bounds(&Font::mono(), b, 0).width;
    let mut swipe = |x: f32, y: f32, phase| {
        rig.step(InputEvent::Scroll(Scroll { delta: vec2(x, y), unit: ScrollUnit::Pixels, phase }));
        rig.ui.get::<TabStripView>(rig.id).unwrap().strip.scroll_x()
    };
    assert_eq!(swipe(0.0, 0.0, ScrollPhase::MayBegin), 0.0);
    // Half a tab, in ten events that sway a little.
    for _ in 0..10 {
        assert_eq!(swipe(-tab / 20.0, 0.5, ScrollPhase::Touching), 0.0);
    }
    let mut at = 0.0;
    for _ in 0..12 {
        at = swipe(-tab / 20.0, -0.5, ScrollPhase::Touching);
    }
    assert!(at > 0.0 && at < tab * 1.5, "one tab went by, not a dozen: {at} of {tab}");
}

#[test]
fn a_cancelled_drag_puts_the_tab_back_and_keeps_the_open_one_in_sight() {
    let mut view = TabStripView::new(strip(10));
    view.strip.set_active(0);
    let mut rig = Rig::new(view, vec2(220.0, 32.0));
    let b = rig.bounds();
    rig.idle();
    let start = vec2(b.x + 20.0, b.y + 12.0);
    rig.step(InputEvent::moved(start));
    rig.step(InputEvent::mouse(MouseButton::Left, true, start));
    rig.step(InputEvent::moved(vec2(b.x + 90.0, b.y + 12.0)));
    rig.step(InputEvent::moved(vec2(b.right() - 3.0, b.y + 12.0)));
    for _ in 0..60 {
        rig.idle();
    }
    rig.key(Key::Escape);
    for _ in 0..4 {
        rig.idle();
    }
    let view = rig.ui.get::<TabStripView>(rig.id).unwrap();
    assert_eq!(view.strip.active(), Some(0), "back where it was");
    let font = rig.ui.font.clone();
    let tab = view.strip.tab_bounds(&font, rig.bounds(), 0);
    assert!(
        tab.x >= rig.bounds().x - 1.0e-3,
        "the open tab is brought back into sight"
    );
}

// ---- theme ---------------------------------------------------------------------------------------------------

fn themed(row_height: Option<f32>, body_scale: Option<f32>) -> Theme {
    let mut theme = Theme::default();
    theme.metrics.row_height = row_height;
    theme.metrics.body_scale = body_scale;
    theme.metrics.font_size = body_scale.map(|_| 13.0);
    theme
}

#[test]
fn a_theme_sets_the_row_height_without_compounding_and_never_over_a_set_one() {
    let mut view = wide_table(3);
    let base = view.table.row_height();
    let theme = themed(Some(40.0), None);
    view.theme_changed(&theme);
    view.theme_changed(&theme);
    assert!(
        near(view.table.row_height(), 40.0),
        "saying it twice is saying it once"
    );
    view.set_text_scale(1.5);
    view.theme_changed(&theme);
    assert!(
        near(view.table.row_height(), 60.0),
        "the text scale applies over the theme's"
    );
    view.theme_changed(&themed(None, None));
    assert!(
        near(view.table.row_height(), (base * 1.5).round()),
        "no theme goes back to the default"
    );
    view.table.set_row_height(31.0);
    view.theme_changed(&theme);
    assert!(
        near(view.table.row_height(), 31.0),
        "a row height that was set stays"
    );
}

#[test]
fn a_theme_with_bigger_text_grows_rows_headers_forms_and_tabs_once() {
    let theme = themed(None, Some(2.0));
    let mut view = wide_table(3);
    view.theme_changed(&theme);
    view.theme_changed(&theme);
    assert!(near(view.table.text_factor(), 2.0));
    assert!(near(view.table.row_height(), 56.0));
    assert!(near(view.text_scale(), 0.0), "what was set is left alone");

    let mut form = form_with(FormKind::Text);
    let base = form.row_height();
    form.theme_changed(&theme);
    form.theme_changed(&theme);
    assert!(near(form.row_height(), base * 2.0));

    let mut tabs = TabStripView::new(strip(2));
    tabs.theme_changed(&theme);
    tabs.theme_changed(&theme);
    // The font of the theme is 13 pixels high, and the words on a tab are usually a little larger than those in a table.
    let grown = 13.0 * 2.0 / text::NAME;
    assert!(near(tabs.strip.tab_height(), (height::STRIP * grown).round()));
    tabs.set_text_scale(2.0);
    assert!(
        near(
            tabs.strip.tab_height(),
            (height::STRIP * grown * 2.0).round()
        ),
        "set over the theme's, not instead of it"
    );
}

#[test]
fn a_list_box_takes_the_theme_row_height_unless_one_was_set() {
    let mut list = horizon_ui::choices::ListBox::new(vec!["a".to_owned(), "b".to_owned()]);
    assert!(near(list.row_height(), 24.0));
    let theme = themed(Some(36.0), None);
    list.theme_changed(&theme);
    list.theme_changed(&theme);
    assert!(near(list.row_height(), 36.0));
    list.set_row_height(20.0);
    list.theme_changed(&themed(Some(50.0), None));
    assert!(
        near(list.row_height(), 20.0),
        "a row height that was set stays"
    );
    list.set_row_height_auto();
    assert!(near(list.row_height(), 50.0));
}

// ---- the gallery's built layout (check-ui-layout) ------------------------------------------------------------

/// The UI of `check-ui-layout` put together the way the gallery does, laid out headless: a grid is as big as its
/// cells and the gaps, and a cell, a row and the number box are pressed where they are drawn.
#[test]
fn a_grid_in_a_stack_is_as_big_as_its_cells_and_its_cells_are_pressed_where_they_are() {
    use horizon_core::{Insets, Origin};
    use horizon_layout::{Direction, Layout};
    use horizon_ui::containers::Group;
    use horizon_ui::controls::{Button, Label};
    use horizon_ui::panels::{Panel, ScrollPanel};

    fn fixed(w: f32, h: f32) -> Style {
        Style {
            size: vec2(w, h),
            min: vec2(w, h),
            max: vec2(w, h),
            ..Style::default()
        }
    }
    let mut ui = Ui::new();
    let panel = ui.add(Panel::new());
    ui.set_style(
        panel,
        Style {
            anchor: Origin::Center,
            pivot: Some(Origin::Center),
            padding: Insets::all(20.0),
            layout: Layout::Stack {
                direction: Direction::Vertical,
                spacing: 12.0,
                stretch: false,
            },
            ..Style::default()
        },
    );
    let mut title = Label::new("Grid, scrolling, numbers");
    title.size = 18.0;
    ui.add_child(panel, title);
    let grid = ui.add_child(panel, Group);
    ui.set_style(
        grid,
        Style {
            layout: Layout::Grid {
                columns: 3,
                spacing: 6.0,
            },
            ..Style::default()
        },
    );
    let cells: Vec<WidgetId> = (0..5)
        .map(|i| {
            let cell = ui.add_child(grid, Button::new(format!("{}", i + 1)));
            ui.set_style(cell, fixed(96.0, 40.0));
            cell
        })
        .collect();
    let mut scroll_panel = ScrollPanel::new().with_padding(Insets::all(4.0));
    scroll_panel.set_content_height(12.0 * 36.0 + 8.0);
    let scroll = ui.add_child(panel, scroll_panel);
    ui.set_style(
        scroll,
        Style {
            size: vec2(300.0, 150.0),
            min: vec2(300.0, 150.0),
            max: vec2(300.0, 150.0),
            layout: Layout::Stack {
                direction: Direction::Vertical,
                spacing: 4.0,
                stretch: false,
            },
            ..Style::default()
        },
    );
    let rows: Vec<WidgetId> = (0..12)
        .map(|i| {
            let row = ui.add_child(scroll, Button::new(format!("row {}", i + 1)));
            ui.set_style(row, fixed(270.0, 32.0));
            row
        })
        .collect();

    let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
    let mut input = InputState::default();
    let mut time = 0.0;
    for _ in 0..30 {
        input.end_frame();
        ui.update(&input, screen, DT);
    }
    let g = ui.bounds(grid).expect("the grid is laid out");
    assert!(
        near(g.width, 3.0 * 96.0 + 2.0 * 6.0),
        "grid width {}",
        g.width
    );
    assert!(near(g.height, 2.0 * 40.0 + 6.0), "grid height {}", g.height);

    let mut click = |ui: &mut Ui, at: Vec2| {
        for event in [
            InputEvent::moved(at),
            InputEvent::mouse(MouseButton::Left, true, at),
            InputEvent::mouse(MouseButton::Left, false, at),
        ] {
            input.end_frame();
            time += 0.02;
            input.push_at(time, event);
            ui.update(&input, screen, DT);
        }
    };
    let center = |ui: &Ui, id: WidgetId| ui.bounds(id).expect("laid out").center();
    let at = center(&ui, cells[4]);
    click(&mut ui, at);
    let pressed = |ui: &mut Ui| {
        ui.drain_actions()
            .filter(|(_, action)| matches!(action, Action::Pressed))
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    let hits = pressed(&mut ui);
    assert!(hits.contains(&cells[4]), "cell 4 was pressed: {hits:?}");
    assert!(!hits.contains(&cells[3]));
    let at = center(&ui, rows[0]);
    click(&mut ui, at);
    let hits = pressed(&mut ui);
    assert!(
        hits.contains(&rows[0]),
        "a row in view was pressed: {hits:?}"
    );
    let _ = scroll;
}

// ---- localization ---------------------------------------------------------------------------------------------

fn language(quit: &str) -> horizon_content::localization::Localization {
    let file = format!("let strings = {{ menu: {{ quit: \"{quit}\" }} }};");
    let source =
        horizon_content::MemorySource::from_embedded(&[("locales/en.hor", file.as_bytes())])
            .unwrap();
    let mut texts = horizon_content::localization::Localization::new();
    texts.load_from_source(&source, "locales", "en").unwrap();
    texts
}

fn laid_out_width(ui: &mut Ui, id: WidgetId) -> f32 {
    let input = InputState::default();
    ui.update(&input, SCREEN, DT);
    ui.bounds(id).expect("laid out").width
}

#[test]
fn a_key_text_is_shown_as_the_locale_has_it_and_stays_the_key() {
    use horizon_ui::controls::{Button, Label};
    let (short, long) = (language("Go"), language("Quit the whole game now"));
    let mut ui = Ui::new();
    let label = ui.add(Label::new("@menu.quit"));
    let button = ui.add(Button::new("@menu.quit"));
    let plain = ui.add(Label::new("Quit"));
    let literal = ui.add(Label::new("@@menu.quit"));

    // No locale: the key is what there is to show
    let key = laid_out_width(&mut ui, label);
    ui.set_locale(Some(short.snapshot()));
    let in_short = laid_out_width(&mut ui, label);
    let button_short = laid_out_width(&mut ui, button);
    ui.set_locale(Some(long.snapshot()));
    let in_long = laid_out_width(&mut ui, label);
    assert!(
        in_short < key,
        "'Go' is narrower than the key: {in_short} {key}"
    );
    assert!(in_long > key, "the long translation is wider than the key");
    assert!(
        laid_out_width(&mut ui, button) > button_short,
        "a button is as wide as its translation"
    );

    // The authored key is never replaced, and plain and literal texts are not looked up
    assert_eq!(ui.get::<Label>(label).unwrap().text(), "@menu.quit");
    assert_eq!(ui.get::<Button>(button).unwrap().label, "@menu.quit");
    let quit = laid_out_width(&mut ui, plain);
    ui.set_locale(Some(short.snapshot()));
    assert!(
        near(laid_out_width(&mut ui, plain), quit),
        "plain text is as it is"
    );
    let at_literal = laid_out_width(&mut ui, literal);
    ui.set_locale(None);
    assert!(
        near(laid_out_width(&mut ui, literal), at_literal),
        "@@key is the text @key, whatever the locale"
    );
    // A language of the UI's own goes before the game's
    ui.set_locale(Some(long.snapshot()));
    ui.set_strings(Some(short.snapshot()));
    assert!(near(laid_out_width(&mut ui, label), in_short));
    ui.set_strings(None);
    assert!(near(laid_out_width(&mut ui, label), in_long));
}
