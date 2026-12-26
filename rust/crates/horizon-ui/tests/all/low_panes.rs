//! A pane that is dragged shut passes through every height, and what is in it is drawn at each of them.

use std::panic::{AssertUnwindSafe, catch_unwind};

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Scroll, ScrollPhase, ScrollUnit};
use horizon_layout::Style;
use horizon_text::TextDocument;
use horizon_ui::choices::{Column, ListBox, Table};
use horizon_ui::containers::{VirtualStackSource, VirtualStackView, VirtualStackWidget};
use horizon_ui::controls::Button;
use horizon_ui::lists::TableView;
use horizon_ui::multibuffer::{MultibufferEditor, MultibufferExcerpt, shared_document};
use horizon_ui::settings::{MemorySource, SettingKind, SettingsPage, UiSetting};
use horizon_ui::{Ui, WidgetId};

fn lines() -> Vec<String> {
    (0..200).map(|n| format!("line {n}")).collect()
}

fn settings(ui: &mut Ui) -> WidgetId {
    let rows = (0..200).map(|n| UiSetting::new(format!("key{n}"), format!("Setting {n}"), SettingKind::Text, "Help").group("Editor · Text"));
    let mut page = SettingsPage::new();
    page.add_source(Box::new(MemorySource::new("editor", rows.collect(), Vec::new())));
    ui.add(page)
}

fn excerpts(ui: &mut Ui) -> WidgetId {
    let mut editor = MultibufferEditor::new();
    let document = shared_document(TextDocument::from_text(&lines().join("\n")));
    editor.add_excerpt(MultibufferExcerpt::new(document, "a", None, 0, 199));
    ui.add(editor)
}

fn table(ui: &mut Ui) -> WidgetId {
    let rows = lines().into_iter().map(|line| vec![line]).collect();
    ui.add(TableView::new(Table::new(vec![Column::new("name", "Name", 100.0)], rows)))
}

#[test]
fn every_scroll_bar_is_drawn_in_a_pane_of_any_height() {
    let kinds: [(&str, fn(&mut Ui) -> WidgetId); 6] = [
        ("settings", settings),
        ("excerpts", excerpts),
        ("table", table),
        ("list", |ui| ui.add(ListBox::new(lines()))),
        ("rows", |ui| ui.add(VirtualStackView::new(lines()))),
        ("widgets", |ui| ui.add(VirtualStackWidget::new(200, VirtualStackSource::new(|n| Box::new(Button::new(format!("{n}"))))))),
    ];
    let mut failed = Vec::new();
    for (name, make) in kinds {
        let mut ui = Ui::new();
        let id = make(&mut ui);
        let mut input = InputState::default();
        // From 300, for a page with a head above its rows, down to nothing.
        let height = (0..=300).rev().find(|height| {
            let size = Vec2::new(400.0, *height as f32);
            let screen = Rect::new(0.0, 0.0, size.x, size.y);
            catch_unwind(AssertUnwindSafe(|| {
                ui.set_style(id, Style { size, ..Default::default() });
                input.mouse = screen.center();
                input.push(InputEvent::Scroll(Scroll {
                    delta: Vec2::new(0.0, -0.1),
                    unit: ScrollUnit::Lines,
                    phase: ScrollPhase::None,
                }));
                ui.update(&input, screen, 0.016);
                input = InputState::default();
                ui.draw(&mut Canvas::new(), 1.0);
            }))
            .is_err()
        });
        failed.extend(height.map(|height| (name, height)));
    }
    assert!(failed.is_empty(), "these end the program at this height: {failed:?}");
}
